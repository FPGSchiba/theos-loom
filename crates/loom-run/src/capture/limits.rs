//! The caps of a capture (spec R-ab), set by the server's `[capture]` section.

use std::time::Duration;

use super::LOGS;

/// The most `capture.json` may hold.
pub(super) const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
/// The most entries a capture folder may hold, folders included: a capture writes five.
pub(super) const MAX_ENTRIES: usize = 64;

/// How long a capture may take and how much it may leave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureLimits {
    /// The capture's wall time, from the start of its container or process; past it, its container (or process) is killed.
    pub timeout: Duration,
    /// How long one export of a captured tree into a folder may take (`loom::inspect`).
    pub export_time: Duration,
    /// The most `run.bundle` may hold.
    pub max_bundle_bytes: u64,
    /// The most each log's copy may hold; a longer log is cut.
    pub max_log_bytes: u64,
}

impl Default for CaptureLimits {
    /// 120 s, 300 s per export, a 1 GiB bundle and 16 MiB per log (R-ab).
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(120),
            export_time: Duration::from_secs(300),
            max_bundle_bytes: 1024 * 1024 * 1024,
            max_log_bytes: 16 * 1024 * 1024,
        }
    }
}

impl CaptureLimits {
    /// The most the whole capture folder may hold (H5): the bundle, every log and the manifest.
    #[must_use]
    pub fn max_total_bytes(&self) -> u64 {
        let logs = u64::try_from(LOGS.len()).unwrap_or(u64::MAX);
        self.max_bundle_bytes
            .saturating_add(self.max_log_bytes.saturating_mul(logs))
            .saturating_add(MAX_MANIFEST_BYTES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_total_is_the_bundle_the_logs_and_the_manifest() {
        let limits = CaptureLimits {
            timeout: Duration::from_secs(1),
            export_time: Duration::from_secs(1),
            max_bundle_bytes: 1000,
            max_log_bytes: 10,
        };
        assert_eq!(limits.max_total_bytes(), 1000 + 30 + MAX_MANIFEST_BYTES);
        let huge = CaptureLimits {
            max_bundle_bytes: u64::MAX,
            ..limits
        };
        assert_eq!(huge.max_total_bytes(), u64::MAX);
    }
}
