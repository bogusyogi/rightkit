//! Size caps of the local logs. The host's renderer log commands use them too.

/// Size cap for `telemetry.log`, the renderer's log.
pub const MAX_TELEMETRY_BYTES: u64 = 10 * 1024 * 1024;
/// Size cap for `diagnostics.log`, shared by every writer of that file.
pub const MAX_DIAGNOSTICS_BYTES: u64 = 2 * 1024 * 1024;
