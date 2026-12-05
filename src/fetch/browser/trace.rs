//! Debug trace of tier-2 browser activity, for finding out how many Bladebro
//! processes (and so how many browser starts) one fetch causes.
//!
//! Off unless `debug.ghost` is on (`donsetch settings set debug.ghost true`,
//! or `DONGHOST_DEBUG=1`). Lines go to stderr through [`crate::diag!`], so an
//! MCP server's lines land in the client's server log. Every line carries the
//! process id (several donsetch processes can share the lanes) and the fetch
//! id of the `web_fetch` call that caused it, so lines from one call can be
//! grouped even when calls overlap.

use std::sync::atomic::{AtomicU64, Ordering};

tokio::task_local! {
    /// Id of the `web_fetch` call this task is serving; set around each
    /// single-URL fetch by the fetch tool.
    pub static FETCH_ID: u64;
}

static NEXT_FETCH_ID: AtomicU64 = AtomicU64::new(1);
static SPAWNS: AtomicU64 = AtomicU64::new(0);

/// Is the trace switched on?
pub fn on() -> bool {
    crate::config::cfg().debug.ghost
}

/// A fresh fetch id for [`FETCH_ID`].
pub fn next_fetch_id() -> u64 {
    NEXT_FETCH_ID.fetch_add(1, Ordering::Relaxed)
}

/// Counts one Bladebro process spawn and returns its process-wide number.
pub fn next_spawn() -> u64 {
    SPAWNS.fetch_add(1, Ordering::Relaxed) + 1
}

/// `f<id>` inside a fetch, `f-` outside one (CLI warm, a spawned task).
pub fn fetch_label() -> String {
    FETCH_ID
        .try_with(|id| format!("f{id}"))
        .unwrap_or_else(|_| "f-".to_string())
}

/// Writes one trace line. Call through [`btrace!`], which checks [`on`] first.
pub fn write(args: std::fmt::Arguments<'_>) {
    write_as(&fetch_label(), args);
}

/// [`write`] with an explicit fetch label, for a line logged just before the
/// fetch's [`FETCH_ID`] scope is entered.
pub fn write_as(label: &str, args: std::fmt::Arguments<'_>) {
    // Milliseconds, truncated to the last ~28 hours: enough to order and time
    // lines within a session without a date library.
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() % 100_000_000)
        .unwrap_or(0);
    crate::diag!("[tier2 {ms} pid{} {label}] {args}", std::process::id());
}

/// Trace line, formatted like `format!`, written only when [`on`].
macro_rules! btrace {
    ($($arg:tt)*) => {
        if $crate::fetch::browser::trace::on() {
            $crate::fetch::browser::trace::write(::std::format_args!($($arg)*));
        }
    };
}
pub(crate) use btrace;
