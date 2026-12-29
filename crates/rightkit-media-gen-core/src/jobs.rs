//! Job error codes and bounds that the store, ledger and local adapters share with the job
//! runner (`rightkit_media_gen::jobs`).

/// Resubmissions after confirmed provider failures are bounded. Only an idempotent adapter is
/// resubmitted automatically; a paid, non-idempotent job that the provider CONFIRMS failed ends
/// `failed` with its reservation released and the user retries explicitly.
pub const MAX_ATTEMPTS: i64 = 3;

/// A paid submit that may already be running remotely is never sent twice
/// without the user's say-so: the job is held as `outcome_unknown`, its
/// reservation kept, until `job resolve`.
///
/// A synchronous paid result that arrived but could not be stored in the
/// library is held under the same status with the distinct error code
/// [`RESULT_RECOVERED`]: the bytes are saved under `<data_dir>/recovered`, the
/// attempt is settled as spent, and only `job resolve --adopt` (store the
/// recovered file, no provider call) or `--abandon` leaves it. `--resubmit` is
/// refused for it.
pub const RESULT_RECOVERED: &str = "result_recovered";

/// A paid provider finished the work (or a download of its finished result failed for good) but
/// nothing usable is in hand: no bytes were received, so nothing can be adopted. The job is held
/// under `outcome_unknown` with this error code and the reservation SETTLED at the estimate (the
/// provider did the work). `--resubmit` is refused (the attempt is settled); `--abandon` closes
/// it, and the user requests the media again explicitly.
pub const RESULT_UNUSABLE: &str = "result_unusable";
