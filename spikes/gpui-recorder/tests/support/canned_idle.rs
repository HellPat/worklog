use super::*;
pub(crate) fn elapsed_timer(quiet: Duration) -> IdleTimer {
    let now = Instant::now();
    IdleTimer {
        quiet_since: now - quiet,
        last_check: now - Duration::from_secs(2),
    }
}
