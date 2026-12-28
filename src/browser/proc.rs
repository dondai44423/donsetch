//! Platform process helpers for short-lived browser probes.
//!
//! Windows-only: a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
//! owns a probe's browser tree, so the kernel kills every process in the
//! job when the last handle closes (including if donsetch crashes). The
//! version probe spawns directly into the job via documented Win32
//! `CreateProcessW` + `PROC_THREAD_ATTRIBUTE_JOB_LIST` — atomic before
//! instruction 0, with no `CREATE_SUSPENDED` and no undocumented `ntdll`
//! imports.

#[cfg(windows)]
use std::fs::File;
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
#[cfg(windows)]
use windows_sys::Win32::Foundation as fnd;
#[cfg(windows)]
use windows_sys::Win32::Security as sec;
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects as job;
#[cfg(windows)]
use windows_sys::Win32::System::Pipes as pipes;
#[cfg(windows)]
use windows_sys::Win32::System::Threading as thr;

/// Owned Windows Job Object that terminates every assigned process when
/// the handle closes. Browser probes use this primitive so job creation,
/// assignment and teardown have one owner.
#[cfg(windows)]
pub(crate) struct KillOnCloseJob {
    handle: fnd::HANDLE,
}

#[cfg(windows)]
impl KillOnCloseJob {
    pub(crate) fn new() -> Result<Self, String> {
        unsafe {
            let handle = job::CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(format!("CreateJobObjectW failed: {}", fnd::GetLastError()));
            }

            let mut info: job::JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = job::JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if job::SetInformationJobObject(
                handle,
                job::JobObjectExtendedLimitInformation,
                &info as *const _ as *const _,
                std::mem::size_of_val(&info) as u32,
            ) == 0
            {
                let error = fnd::GetLastError();
                fnd::CloseHandle(handle);
                return Err(format!("SetInformationJobObject failed: {error}"));
            }
            Ok(Self { handle })
        }
    }

    pub(crate) fn raw_handle(&self) -> fnd::HANDLE {
        self.handle
    }
}

#[cfg(windows)]
impl Drop for KillOnCloseJob {
    fn drop(&mut self) {
        unsafe {
            fnd::CloseHandle(self.handle);
        }
    }
}

/// Child process spawned atomically inside a [`KillOnCloseJob`] with a piped
/// stdout handle and `NUL` stdin/stderr.
#[cfg(windows)]
pub(crate) struct JobChild {
    process: OwnedHandle,
    stdout: Option<File>,
}

#[cfg(windows)]
impl JobChild {
    pub(crate) fn take_stdout(&mut self) -> Option<File> {
        self.stdout.take()
    }

    /// Non-blocking exit poll. Returns `Ok(Some(exit_code))` once the direct
    /// child has exited, `Ok(None)` while it is still running.
    pub(crate) fn try_wait_code(&self) -> Result<Option<u32>, String> {
        // SAFETY: `self.process` is a valid owned process handle.
        let wait = unsafe { thr::WaitForSingleObject(self.process.as_raw_handle(), 0) };
        if wait == fnd::WAIT_TIMEOUT {
            return Ok(None);
        }
        if wait != fnd::WAIT_OBJECT_0 {
            return Err(format!("WaitForSingleObject failed: {}", unsafe {
                fnd::GetLastError()
            }));
        }
        let mut code = 0_u32;
        if unsafe { thr::GetExitCodeProcess(self.process.as_raw_handle(), &mut code) } == 0 {
            return Err(format!("GetExitCodeProcess failed: {}", unsafe {
                fnd::GetLastError()
            }));
        }
        Ok(Some(code))
    }

    pub(crate) fn terminate_and_wait(&self) {
        // SAFETY: `self.process` is a valid owned process handle.
        unsafe {
            let _ = thr::TerminateProcess(self.process.as_raw_handle(), 1);
            let _ = thr::WaitForSingleObject(self.process.as_raw_handle(), 5_000);
        }
    }
}

/// Spawn `cmd` directly inside `job` using `CreateProcessW` +
/// `PROC_THREAD_ATTRIBUTE_JOB_LIST` + `PROC_THREAD_ATTRIBUTE_HANDLE_LIST`.
///
/// The kernel binds the child to `job` atomically before its first instruction
/// executes, avoiding `CREATE_SUSPENDED` and undocumented `ntdll` calls while
/// restricting inherited handles strictly to the child's stdio handles.
#[cfg(windows)]
pub(crate) fn spawn_in_job_with_stdout(
    cmd: &std::process::Command,
    job: &KillOnCloseJob,
) -> Result<JobChild, String> {
    use std::os::windows::ffi::OsStrExt;

    // Documented Win32 ProcThreadAttributeValue constants from processthreadsapi.h:
    // ProcThreadAttributeValue(2, FALSE, TRUE, FALSE) = 0x0002_0002
    // ProcThreadAttributeValue(13, FALSE, TRUE, FALSE) = 0x0002_000D
    const ATTR_HANDLE_LIST: usize = 0x0002_0002;
    const ATTR_JOB_LIST: usize = 0x0002_000D;

    let mut sa: sec::SECURITY_ATTRIBUTES = unsafe { std::mem::zeroed() };
    sa.nLength = std::mem::size_of::<sec::SECURITY_ATTRIBUTES>() as u32;
    sa.bInheritHandle = 1;

    let mut read_raw: fnd::HANDLE = std::ptr::null_mut();
    let mut write_raw: fnd::HANDLE = std::ptr::null_mut();
    if unsafe { pipes::CreatePipe(&mut read_raw, &mut write_raw, &sa, 0) } == 0 {
        return Err(format!("CreatePipe failed: {}", unsafe {
            fnd::GetLastError()
        }));
    }
    // SAFETY: `CreatePipe` succeeded and returned two freshly owned handles.
    let read_file = unsafe { File::from_raw_handle(read_raw) };
    let write_handle = unsafe { OwnedHandle::from_raw_handle(write_raw) };

    if unsafe { fnd::SetHandleInformation(read_file.as_raw_handle(), fnd::HANDLE_FLAG_INHERIT, 0) }
        == 0
    {
        return Err(format!("SetHandleInformation(read) failed: {}", unsafe {
            fnd::GetLastError()
        }));
    }

    let nul_file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("NUL")
        .map_err(|e| format!("open NUL for probe stdio: {e}"))?;
    if unsafe {
        fnd::SetHandleInformation(
            nul_file.as_raw_handle(),
            fnd::HANDLE_FLAG_INHERIT,
            fnd::HANDLE_FLAG_INHERIT,
        )
    } == 0
    {
        return Err(format!("SetHandleInformation(NUL) failed: {}", unsafe {
            fnd::GetLastError()
        }));
    }

    let mut attr_size: usize = 0;
    unsafe {
        let _ = thr::InitializeProcThreadAttributeList(std::ptr::null_mut(), 2, 0, &mut attr_size);
    }
    if attr_size == 0 {
        return Err(format!(
            "InitializeProcThreadAttributeList(size) failed: {}",
            unsafe { fnd::GetLastError() }
        ));
    }
    let mut attr_storage = vec![0usize; attr_size.div_ceil(std::mem::size_of::<usize>())];
    let attr_list = attr_storage.as_mut_ptr() as thr::LPPROC_THREAD_ATTRIBUTE_LIST;
    if unsafe { thr::InitializeProcThreadAttributeList(attr_list, 2, 0, &mut attr_size) } == 0 {
        return Err(format!(
            "InitializeProcThreadAttributeList failed: {}",
            unsafe { fnd::GetLastError() }
        ));
    }

    struct AttrGuard(thr::LPPROC_THREAD_ATTRIBUTE_LIST);
    impl Drop for AttrGuard {
        fn drop(&mut self) {
            unsafe {
                thr::DeleteProcThreadAttributeList(self.0);
            }
        }
    }
    let _attr_guard = AttrGuard(attr_list);

    let mut inherited_handles = [nul_file.as_raw_handle(), write_handle.as_raw_handle()];
    if unsafe {
        thr::UpdateProcThreadAttribute(
            attr_list,
            0,
            ATTR_HANDLE_LIST,
            inherited_handles.as_mut_ptr().cast(),
            std::mem::size_of_val(&inherited_handles),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(format!(
            "UpdateProcThreadAttribute(HANDLE_LIST) failed: {}",
            unsafe { fnd::GetLastError() }
        ));
    }

    let mut job_handles = [job.raw_handle()];
    if unsafe {
        thr::UpdateProcThreadAttribute(
            attr_list,
            0,
            ATTR_JOB_LIST,
            job_handles.as_mut_ptr().cast(),
            std::mem::size_of_val(&job_handles),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
    {
        return Err(format!(
            "UpdateProcThreadAttribute(JOB_LIST) failed: {}",
            unsafe { fnd::GetLastError() }
        ));
    }

    let program = cmd.get_program();
    let app_name_w: Option<Vec<u16>> = {
        let s = program.to_string_lossy();
        if s.contains('\\') || s.contains('/') {
            Some(program.encode_wide().chain(std::iter::once(0)).collect())
        } else {
            None
        }
    };
    let args: Vec<&std::ffi::OsStr> = cmd.get_args().collect();
    let mut cmdline_w = encode_windows_cmdline_w(program, &args);

    let env_block_w = build_windows_env_block_w(cmd);
    let cwd_w: Option<Vec<u16>> = cmd.get_current_dir().map(|d| {
        d.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    });

    let mut si: thr::STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    si.StartupInfo.cb = std::mem::size_of::<thr::STARTUPINFOEXW>() as u32;
    si.StartupInfo.dwFlags = thr::STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = nul_file.as_raw_handle();
    si.StartupInfo.hStdOutput = write_handle.as_raw_handle();
    si.StartupInfo.hStdError = nul_file.as_raw_handle();
    si.lpAttributeList = attr_list;

    let mut flags = thr::EXTENDED_STARTUPINFO_PRESENT | thr::CREATE_NO_WINDOW;
    if env_block_w.is_some() {
        flags |= thr::CREATE_UNICODE_ENVIRONMENT;
    }

    let mut pi: thr::PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe {
        thr::CreateProcessW(
            app_name_w.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
            cmdline_w.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            1, // bInheritHandles = TRUE (scoped strictly to ATTR_HANDLE_LIST)
            flags,
            env_block_w
                .as_ref()
                .map_or(std::ptr::null(), |b| b.as_ptr().cast()),
            cwd_w.as_ref().map_or(std::ptr::null(), Vec::as_ptr),
            &si.StartupInfo,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(format!(
            "spawn browser version probe: OS error {}",
            unsafe { fnd::GetLastError() }
        ));
    }

    // Close the primary thread handle immediately; process lifecycle is tracked
    // via `pi.hProcess` and reaped atomically via `job`.
    unsafe {
        let _ = fnd::CloseHandle(pi.hThread);
    }
    // SAFETY: `CreateProcessW` succeeded and returned a valid process handle.
    let process = unsafe { OwnedHandle::from_raw_handle(pi.hProcess) };
    // Drop the parent's write end of stdout and NUL handle right away so EOF
    // is observed as soon as the child tree finishes writing.
    drop(write_handle);
    drop(nul_file);

    Ok(JobChild {
        process,
        stdout: Some(read_file),
    })
}

/// Format a Windows `CreateProcessW` command line following Microsoft's
/// `CommandLineToArgvW` quoting rules (matching Rust `std::process::Command`).
#[cfg(any(windows, test))]
fn format_windows_cmdline(program: &str, args: &[&str]) -> String {
    let mut out = String::new();
    append_windows_arg(&mut out, program, true);
    for arg in args {
        out.push(' ');
        append_windows_arg(&mut out, arg, false);
    }
    out
}

#[cfg(any(windows, test))]
fn append_windows_arg(out: &mut String, arg: &str, force_quote_on_space: bool) {
    let needs_quote = arg.is_empty()
        || arg.contains([' ', '\t', '"'])
        || (force_quote_on_space && arg.contains('\t'));
    if !needs_quote {
        out.push_str(arg);
        return;
    }
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                for _ in 0..(backslashes * 2 + 1) {
                    out.push('\\');
                }
                out.push('"');
                backslashes = 0;
            }
            _ => {
                for _ in 0..backslashes {
                    out.push('\\');
                }
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
}

#[cfg(windows)]
fn encode_windows_cmdline_w(program: &std::ffi::OsStr, args: &[&std::ffi::OsStr]) -> Vec<u16> {
    let prog = program.to_string_lossy();
    let arg_strings: Vec<std::borrow::Cow<'_, str>> =
        args.iter().map(|a| a.to_string_lossy()).collect();
    let arg_refs: Vec<&str> = arg_strings.iter().map(|s| s.as_ref()).collect();
    let line = format_windows_cmdline(&prog, &arg_refs);
    line.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Build a UTF-16 `CREATE_UNICODE_ENVIRONMENT` block when `cmd` overrides any
/// environment variable; returns `None` when the child can inherit unchanged.
#[cfg(windows)]
fn build_windows_env_block_w(cmd: &std::process::Command) -> Option<Vec<u16>> {
    use std::collections::BTreeMap;
    use std::os::windows::ffi::OsStrExt;

    let overrides: Vec<(&std::ffi::OsStr, Option<&std::ffi::OsStr>)> = cmd.get_envs().collect();
    if overrides.is_empty() {
        return None;
    }

    let fold = |s: &std::ffi::OsStr| -> Vec<u16> {
        s.to_string_lossy().to_uppercase().encode_utf16().collect()
    };

    let mut env: BTreeMap<Vec<u16>, (Vec<u16>, Vec<u16>)> = BTreeMap::new();
    for (k, v) in std::env::vars_os() {
        env.insert(
            fold(&k),
            (k.encode_wide().collect(), v.encode_wide().collect()),
        );
    }
    for (k, v) in overrides {
        let key = fold(k);
        match v {
            Some(val) => {
                env.insert(
                    key,
                    (k.encode_wide().collect(), val.encode_wide().collect()),
                );
            }
            None => {
                env.remove(&key);
            }
        }
    }

    let mut block: Vec<u16> = Vec::new();
    for (_, (k, v)) in env {
        block.extend_from_slice(&k);
        block.push(b'=' as u16);
        block.extend_from_slice(&v);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    Some(block)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_cmdline_quotes_spaces_embedded_quotes_and_trailing_backslashes() {
        assert_eq!(
            format_windows_cmdline(
                r"C:\Program Files\Google\Chrome\chrome.exe",
                &[
                    "--version",
                    r"--user-data-dir=C:\Users\A B\dir\",
                    r#"say "hi""#,
                    "",
                ],
            ),
            r#""C:\Program Files\Google\Chrome\chrome.exe" --version "--user-data-dir=C:\Users\A B\dir\\" "say \"hi\"" """#
        );
        assert_eq!(
            format_windows_cmdline("chrome.exe", &["--headless=new"]),
            "chrome.exe --headless=new"
        );
    }
}
