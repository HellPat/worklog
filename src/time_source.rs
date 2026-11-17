//! Time is a dependency: deterministic tests advance it without sleeping.
use std::time::{Duration, Instant};

pub trait TimeSource {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}
#[derive(Default)]
pub struct SystemTime;
impl TimeSource for SystemTime {
    fn now(&self) -> Instant {
        Instant::now()
    }
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_time_is_monotonic() {
        let before = SystemTime.now();
        SystemTime.sleep(Duration::ZERO);
        assert!(SystemTime.now() >= before);
    }
}
