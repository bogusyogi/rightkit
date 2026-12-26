//! OS user verification for the app lock, through `rightkit_credentials::os_auth`: Windows Hello on
//! Windows; Touch ID, Apple Watch or the account password on macOS. Other platforms report the lock
//! as unavailable. A prompt is one at a time per process, bounded by a timeout, and never shown while
//! `RIGHTKIT_NO_KEYCHAIN` is set.

use rightkit_credentials::os_auth::{self, Availability, OsAuthError, Request};

/// Whether the platform can verify the user right now; the error says why not. Never prompts.
pub fn native_available() -> Result<(), String> {
    availability_result(os_auth::availability())
}

/// Prompt the user to verify. `Ok(false)` means the user canceled; anything else that is not a
/// verified user is an error.
pub fn verify_user(reason: &str) -> Result<bool, String> {
    verdict(os_auth::authenticate(&Request::new(reason)))
}

/// Verify with a window as the prompt owner so the prompt is parented to (and shown above) the
/// app. `hwnd` is the native window handle as an integer; pass `None` when no window exists yet
/// (start-up). A given window that cannot own the prompt is an error. Platforms without an
/// owner-window concept (macOS shows its own sheet) ignore it.
pub fn verify_user_for_window(hwnd: Option<isize>, reason: &str) -> Result<bool, String> {
    let request = Request::new(reason);
    let request = match hwnd {
        Some(handle) => request.owner_window(handle),
        None => request,
    };
    verdict(os_auth::authenticate(&request))
}

/// Only a person's own cancel is `Ok(false)`: callers show it as "canceled".
fn verdict<T>(outcome: Result<T, OsAuthError>) -> Result<bool, String> {
    let error = match outcome {
        Ok(_) => return Ok(true),
        Err(OsAuthError::Cancelled) => return Ok(false),
        Err(error) => error,
    };
    Err(match error {
        OsAuthError::Failed => "Verification failed.".into(),
        OsAuthError::LockedOut => {
            "Too many failed attempts. Unlock this computer with its password, then try again."
                .into()
        }
        OsAuthError::SystemCancelled => "The system closed the verification prompt.".into(),
        OsAuthError::Timeout => "Verification timed out.".into(),
        OsAuthError::Busy => "Another verification prompt is already open.".into(),
        OsAuthError::NotEnrolled => NOT_ENROLLED.into(),
        OsAuthError::DisabledByPolicy => DISABLED_BY_POLICY.into(),
        OsAuthError::Unavailable => UNAVAILABLE.into(),
        OsAuthError::Unsupported => UNSUPPORTED.into(),
        OsAuthError::Guarded => GUARDED.into(),
        other => format!("Verification could not run: {other}."),
    })
}

fn availability_result(availability: Availability) -> Result<(), String> {
    Err(match availability {
        Availability::Available => return Ok(()),
        Availability::NotEnrolled => NOT_ENROLLED,
        Availability::DisabledByPolicy => DISABLED_BY_POLICY,
        Availability::Busy => "Verification is busy. Try again shortly.",
        Availability::Unsupported => UNSUPPORTED,
        Availability::Guarded => GUARDED,
        _ => UNAVAILABLE,
    }
    .into())
}

const NOT_ENROLLED: &str = "No password, PIN or biometric is set up for this user.";
const DISABLED_BY_POLICY: &str = "Verification is disabled by policy.";
const UNAVAILABLE: &str = "Verification is not available on this computer right now.";
const UNSUPPORTED: &str = "App lock is only available on Windows and macOS.";
const GUARDED: &str =
    "Verification is turned off for this run (RIGHTKIT_NO_KEYCHAIN), so the app stays locked.";

#[cfg(test)]
mod mapping_tests {
    use super::*;

    #[test]
    fn only_a_persons_cancel_is_reported_as_canceled() {
        assert_eq!(verdict(Ok(())), Ok(true));
        assert_eq!(verdict::<()>(Err(OsAuthError::Cancelled)), Ok(false));
        for error in [
            OsAuthError::Unsupported,
            OsAuthError::Unavailable,
            OsAuthError::NotEnrolled,
            OsAuthError::DisabledByPolicy,
            OsAuthError::Busy,
            OsAuthError::Guarded,
            OsAuthError::SystemCancelled,
            OsAuthError::Failed,
            OsAuthError::LockedOut,
            OsAuthError::Timeout,
            OsAuthError::Invalid("reason is empty"),
            OsAuthError::Os { op: "x", code: 1 },
        ] {
            let message = verdict::<()>(Err(error));
            assert!(
                matches!(&message, Err(text) if !text.is_empty()),
                "{error:?}: {message:?}"
            );
        }
    }

    #[test]
    fn only_available_is_available() {
        assert_eq!(availability_result(Availability::Available), Ok(()));
        for availability in [
            Availability::NotEnrolled,
            Availability::DisabledByPolicy,
            Availability::Busy,
            Availability::Unavailable,
            Availability::Unsupported,
            Availability::Guarded,
        ] {
            assert!(
                availability_result(availability).is_err(),
                "{availability:?}"
            );
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    /// Asked on short threads, as `verify_user` does. The second question used to end the process. Shows no prompt.
    #[test]
    fn asking_again_after_the_first_thread_ended_is_answered() {
        for _ in 0..5 {
            let asked = std::thread::spawn(|| {
                use windows::Win32::System::WinRT::{
                    RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
                };
                let initialised = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
                let _ = super::native_available();
                if initialised {
                    unsafe { RoUninitialize() };
                }
            });
            assert!(asked.join().is_ok());
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}
