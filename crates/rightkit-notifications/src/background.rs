//! A notification raised from its own thread, so the caller never waits on the system.

use crate::{Client, Error, Notification};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

/// What went wrong on the notification's thread.
#[derive(Debug)]
pub enum Failure {
    /// COM could not be initialised (the `HRESULT`); the send is still tried.
    ComInit(i32),
    Send(Error),
}

/// Shows `notification` as `app_id` on a new thread with COM initialised; `report` hears what
/// failed there.
pub fn send(
    app_id: &str,
    thread_name: &str,
    notification: Notification,
    report: impl Fn(Failure) + Send + 'static,
) -> std::io::Result<()> {
    let client = Client::new(app_id);
    std::thread::Builder::new()
        .name(thread_name.into())
        .spawn(move || {
            // SAFETY: plain COM initialisation of a thread that only this closure uses.
            let initialised = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            if initialised.is_err() {
                report(Failure::ComInit(initialised.0));
            }
            if let Err(error) = client.send(&notification) {
                report(Failure::Send(error));
            }
        })?;
    Ok(())
}
