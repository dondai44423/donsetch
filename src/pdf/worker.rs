//! One bounded PDFium process per document. No filenames, URLs, or page
//! bytes in argv. Both cancellation and deadline expiry close the pipes.
use super::{ParsedPdf, PdfFailure};
use std::io::{Read, Write};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const OUTPUT: u64 = 64 << 20;
const MEMORY: u64 = 3 << 30;
static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

#[cfg(unix)]
fn limits() -> std::io::Result<()> {
    for (name, resource, limit) in [
        ("CPU", libc::RLIMIT_CPU, 300_u64),
        #[cfg(not(target_os = "macos"))]
        ("address space", libc::RLIMIT_AS, MEMORY),
    ] {
        let mut r = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // SAFETY: pointers reference live rlimit values. Only lower existing limits.
        unsafe {
            if libc::getrlimit(resource, &mut r) != 0 {
                let e = std::io::Error::last_os_error();
                return Err(std::io::Error::new(
                    e.kind(),
                    format!("read {name} limit: {e}"),
                ));
            }
            r.rlim_cur = r.rlim_cur.min(limit as libc::rlim_t);
            r.rlim_max = r.rlim_cur;
            if libc::setrlimit(resource, &r) != 0 {
                let e = std::io::Error::last_os_error();
                return Err(std::io::Error::new(
                    e.kind(),
                    format!("set {name} limit: {e}"),
                ));
            }
        }
    }
    // Darwin can reject a finite RLIMIT_DATA before the first read (#532).
    // Watch the worker's peak resident bytes instead, including during native
    // calls. This thread lives only for the lifetime of this one-shot child.
    #[cfg(target_os = "macos")]
    {
        check_memory()?;
        std::thread::Builder::new()
            .name("pdf-memory".into())
            .spawn(|| {
                loop {
                    std::thread::sleep(Duration::from_millis(20));
                    if let Err(error) = check_memory() {
                        crate::diag!("PDF worker: {error}");
                        std::process::exit(1);
                    }
                }
            })?;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn check_memory() -> std::io::Result<()> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage initializes the output on success. Darwin reports
    // ru_maxrss in bytes, unlike Linux which reports KiB.
    let peak = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        usage.assume_init().ru_maxrss
    };
    if peak as u64 > MEMORY {
        return Err(std::io::Error::other("PDF worker memory limit reached"));
    }
    Ok(())
}

#[cfg(windows)]
fn limits() -> std::io::Result<()> {
    use windows_sys::Win32::System::{JobObjects as job, Threading::GetCurrentProcess};
    // SAFETY: this short-lived child owns the handle until process exit.
    unsafe {
        let handle = job::CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if handle.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let mut info: job::JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags =
            job::JOB_OBJECT_LIMIT_PROCESS_MEMORY | job::JOB_OBJECT_LIMIT_PROCESS_TIME;
        info.ProcessMemoryLimit = MEMORY as usize;
        info.BasicLimitInformation.PerProcessUserTimeLimit = 300 * 10_000_000;
        if job::SetInformationJobObject(
            handle,
            job::JobObjectExtendedLimitInformation,
            &info as *const _ as *const _,
            std::mem::size_of_val(&info) as u32,
        ) == 0
            || job::AssignProcessToJobObject(handle, GetCurrentProcess()) == 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Private child entry point. Read one document, write one typed result.
pub fn serve() -> Result<(), Box<dyn std::error::Error>> {
    limits()?;
    let mut body = Vec::new();
    let limit = super::input_limit();
    std::io::stdin()
        .lock()
        .take(limit + 1)
        .read_to_end(&mut body)?;
    if body.len() as u64 > limit {
        return Err("PDF input too large".into());
    }
    let parsed = super::parse(&body);
    // Even short parses can cross the limit between watchdog samples.
    #[cfg(target_os = "macos")]
    check_memory()?;
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    serde_json::to_writer(&mut out, &parsed)?;
    out.flush()?;
    Ok(())
}

pub(crate) async fn run(
    body: &[u8],
    budget: Duration,
) -> Result<Result<ParsedPdf, PdfFailure>, String> {
    // Reject before spawning: otherwise the child closes stdin at the cap
    // while the parent is still writing, losing the document error to EPIPE.
    if body.len() as u64 > super::input_limit() {
        return Ok(Err(PdfFailure::TooLarge(body.len())));
    }
    let mut command = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    command.arg("__pdf-worker");
    let bytes = tokio::time::timeout(budget, exchange(command, body))
        .await
        .map_err(|_| "PDF extraction timed out".to_string())??;
    serde_json::from_slice(&bytes).map_err(|e| format!("PDF worker response: {e}"))
}

async fn exchange(mut cmd: Command, body: &[u8]) -> Result<Vec<u8>, String> {
    let permit = WORKERS.acquire().await.map_err(|e| e.to_string())?;
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("PDF worker: {e}"))?;
    let mut input = child.stdin.take().ok_or("PDF worker input")?;
    let output = child.stdout.take().ok_or("PDF worker output")?;
    // The reaper owns capacity until the OS has reaped the worker. Closing
    // the sender by dropping this future stops even a stuck native call.
    let (cancel, detached) = tokio::sync::oneshot::channel::<()>();
    let reaper = tokio::spawn(async move {
        let _permit = permit;
        tokio::select! {
            status=child.wait()=>status,
            _=detached=>{let _=child.start_kill();child.wait().await}
        }
    });
    input
        .write_all(body)
        .await
        .map_err(|e| format!("PDF input: {e}"))?;
    drop(input);
    let mut bytes = Vec::new();
    output
        .take(OUTPUT + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| format!("PDF output: {e}"))?;
    if bytes.len() as u64 > OUTPUT {
        return Err("PDF worker output limit reached".into());
    }
    let status = reaper
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    drop(cancel);
    if !status.success() {
        return Err(format!("PDF worker stopped: {status}"));
    }
    Ok(bytes)
}

// Resource limits affect the whole process. nextest isolates this test
// from other tests, including on the macOS platform lane.
#[cfg(all(test, unix))]
#[test]
fn pdf_worker_can_install_limits_before_reading_input() {
    limits().expect("install PDF worker limits");
    let mut cpu = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: cpu is writable for the entire call.
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_CPU, &mut cpu) }, 0);
    assert!(cpu.rlim_cur <= 300 && cpu.rlim_max <= 300);
}

#[cfg(all(test, unix))]
#[tokio::test]
async fn cancelling_pdf_work_reaps_the_process_before_reuse() {
    for _ in 0..4 {
        let mut command = Command::new("sleep");
        command.arg("30");
        assert!(
            tokio::time::timeout(Duration::from_millis(25), exchange(command, b""))
                .await
                .is_err()
        );
        let both = tokio::time::timeout(Duration::from_secs(1), WORKERS.acquire_many(2))
            .await
            .unwrap()
            .unwrap();
        drop(both);
    }
}
