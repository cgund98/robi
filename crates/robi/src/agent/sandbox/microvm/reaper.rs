//! The idle sweep and the orphan sweep.
//!
//! A VM that outlives Robi keeps its shares and its network open, so two things
//! look for one. The idle sweep stops a VM nothing has run in for
//! [`IDLE_TIMEOUT`] (the container mechanism's constant, shared rather than
//! copied). The orphan sweep runs once at startup and stops any VM whose
//! `run.pid` names a Robi process that is gone. An attached VM already dies with
//! its parent (spike S7), so the sweep is the backstop for a VM that was started
//! some other way.

use std::time::Duration;

use tokio::time::{interval_at, Instant, MissedTickBehavior};

pub use crate::agent::sandbox::container::reaper::{IDLE_TIMEOUT, REAP_INTERVAL};

use super::{disk, Registry};

/// Starts both sweeps on the current runtime. Returns immediately.
pub fn spawn() {
    tokio::spawn(async {
        sweep_orphans().await;
        // The first tick is one interval away, so startup starts no VM.
        let start = Instant::now() + REAP_INTERVAL;
        let mut ticker = interval_at(start, REAP_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            ticker.tick().await;
            let reaped = Registry::global().sweep_idle(IDLE_TIMEOUT).await;
            if reaped.is_empty() {
                tracing::debug!("idle microvm sweep found nothing to stop");
            }
        }
    });
}

/// Stops every VM whose Robi process is gone, and forgets its `run.pid`. The
/// session's disks stay: the session may still exist.
pub async fn sweep_orphans() {
    let Some(layout) = Registry::global().layout() else {
        return;
    };
    let found = {
        let layout = layout.clone();
        crate::agent::blocking::call(move || disk::read_run_pids(&layout))
            .await
            .unwrap_or_default()
    };
    for entry in found {
        if entry.robi_pid == std::process::id() || process_alive(entry.robi_pid) {
            continue;
        }
        tracing::info!(sandbox = %entry.sandbox, "stopping a microvm left by a dead process");
        super::kill_by_name(&layout, &entry.sandbox).await;
        let _ = std::fs::remove_file(entry.session_dir.join("run.pid"));
    }
}

/// Whether `pid` names a live process. Signal 0 checks without sending.
pub fn process_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // `EPERM` still means the process exists.
        let result = unsafe { kill_process(pid as i32, 0) };
        result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

#[cfg(unix)]
unsafe extern "C" {
    #[link_name = "kill"]
    fn kill_process(pid: i32, sig: i32) -> i32;
}

/// Whether `last_used` is old enough to stop. The same rule as the container's.
pub fn is_reapable(last_used: Instant, now: Instant, timeout: Duration) -> bool {
    now.saturating_duration_since(last_used) >= timeout
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_process_is_alive_and_an_absurd_pid_is_not() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(i32::MAX as u32 - 1));
    }

    #[tokio::test]
    async fn the_idle_rule_is_inclusive_and_shared() {
        let start = Instant::now();
        assert!(!is_reapable(
            start,
            start + IDLE_TIMEOUT - Duration::from_secs(1),
            IDLE_TIMEOUT
        ));
        assert!(is_reapable(start, start + IDLE_TIMEOUT, IDLE_TIMEOUT));
        assert_eq!(
            IDLE_TIMEOUT,
            crate::agent::sandbox::container::reaper::IDLE_TIMEOUT
        );
    }
}
