//! How long a flush still waits before it may commit (spec §5.6 step 2, R-q).

use std::time::{Duration, SystemTime};

/// What is left of `interval` after the last `_state/` commit at `last_state_commit`.
///
/// No commit yet, or one older than `interval`, leaves nothing to wait. A commit dated after
/// `now` (a clock that went back) waits one whole `interval`, never longer.
#[must_use]
pub fn remaining(
    last_state_commit: Option<SystemTime>,
    now: SystemTime,
    interval: Duration,
) -> Duration {
    let Some(last) = last_state_commit else {
        return Duration::ZERO;
    };
    match now.duration_since(last) {
        Ok(elapsed) => interval.saturating_sub(elapsed),
        Err(_) => interval,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INTERVAL: Duration = Duration::from_secs(60);

    fn at(seconds: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
    }

    // AC: TU-02.3
    #[test]
    fn none_means_now() {
        assert_eq!(remaining(None, at(1000), INTERVAL), Duration::ZERO);
    }

    // AC: TU-02.3
    #[test]
    fn old_commit_means_now() {
        assert_eq!(remaining(Some(at(100)), at(1000), INTERVAL), Duration::ZERO);
    }

    // AC: TU-02.3
    #[test]
    fn recent_commit_waits_the_rest() {
        assert_eq!(
            remaining(Some(at(980)), at(1000), INTERVAL),
            Duration::from_secs(40)
        );
    }

    // AC: TU-02.3
    #[test]
    fn future_commit_waits_one_interval() {
        assert_eq!(remaining(Some(at(2000)), at(1000), INTERVAL), INTERVAL);
    }
}
