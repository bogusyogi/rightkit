//! A notification raised from its own thread, so the caller never waits on the system.

use std::marker::PhantomData;

use crate::{Client, Error, Notification};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// What went wrong on the notification's thread.
#[derive(Debug)]
pub enum Failure {
    /// COM could not be initialised (the `HRESULT`); the send is still tried.
    ComInit(i32),
    Send(Error),
}

/// Thread-affine RAII guard pairing any successful `CoInitializeEx` (`S_OK` or `S_FALSE`) with a
/// matching `CoUninitialize` on drop, after every notification object created in the scope drops.
struct ComGuard {
    _not_send: PhantomData<*mut ()>,
}

impl ComGuard {
    fn init_mta() -> Result<Self, i32> {
        // SAFETY: plain COM initialization on the current thread; `Drop` balances any successful
        // HRESULT (`S_OK` or `S_FALSE`) with `CoUninitialize` on this same thread.
        let initialised = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if initialised.is_ok() {
            Ok(Self {
                _not_send: PhantomData,
            })
        } else {
            Err(initialised.0)
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: `ComGuard` is `!Send` and is constructed only after a successful `CoInitializeEx`
        // on the current thread.
        unsafe { CoUninitialize() };
    }
}

fn run_with_com(report: &(impl Fn(Failure) + ?Sized), send: impl FnOnce() -> Result<(), Error>) {
    // Declared first so `_com` drops last, after any COM/WinRT objects touched by `send`.
    let _com = match ComGuard::init_mta() {
        Ok(guard) => Some(guard),
        Err(hr) => {
            report(Failure::ComInit(hr));
            None
        }
    };
    if let Err(error) = send() {
        report(Failure::Send(error));
    }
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
            run_with_com(&report, || client.send(&notification).map(|_| ()));
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_OK};
    use windows::Win32::System::Com::{
        CoGetApartmentType, APTTYPE, APTTYPEQUALIFIER, APTTYPEQUALIFIER_NONE, APTTYPE_MTA,
        COINIT_APARTMENTTHREADED,
    };

    /// On an uninitialized thread (even if another thread in the process holds MTA), entering STA
    /// returns `S_OK`. If MTA was leaked on this thread, entering STA fails with `RPC_E_CHANGED_MODE`.
    fn assert_thread_com_uninitialized() {
        // SAFETY: probing COM apartment state on the current test thread, balanced immediately.
        let probe = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        assert_eq!(
            probe, S_OK,
            "expected COM to be uninitialized on this thread, got HRESULT {:#010x}",
            probe.0 as u32
        );
        // SAFETY: matches the `S_OK` probe above on this thread.
        unsafe { CoUninitialize() };
    }

    #[test]
    fn com_is_balanced_on_success_and_send_error_exits() {
        // 1. Success exit on a fresh worker thread.
        std::thread::spawn(|| {
            let failures = Mutex::new(Vec::new());
            run_with_com(&|f| failures.lock().unwrap().push(f), || {
                let mut apt = APTTYPE(0);
                let mut qual = APTTYPEQUALIFIER(0);
                // SAFETY: valid out-pointers on this thread.
                unsafe { CoGetApartmentType(&mut apt, &mut qual) }.unwrap();
                assert_eq!(apt, APTTYPE_MTA);
                assert_eq!(qual, APTTYPEQUALIFIER_NONE);
                Ok(())
            });
            assert!(failures.lock().unwrap().is_empty());
            assert_thread_com_uninitialized();
        })
        .join()
        .unwrap();

        // 2. Send-error exit (empty title rejected by Client::send) on a fresh worker thread.
        std::thread::spawn(|| {
            let failures = Mutex::new(Vec::new());
            let client = Client::new("rightkit.test.notifications");
            let empty_title = Notification::new("");
            run_with_com(&|f| failures.lock().unwrap().push(f), || {
                client.send(&empty_title).map(|_| ())
            });
            let recorded = failures.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert!(matches!(recorded[0], Failure::Send(_)));
            drop(recorded);
            assert_thread_com_uninitialized();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn com_is_balanced_on_s_false_and_not_over_uninitialized_on_changed_mode() {
        // 1. Pre-initialized MTA -> internal CoInitializeEx returns S_FALSE -> must still uninit.
        std::thread::spawn(|| {
            // SAFETY: balanced by the matching CoUninitialize below.
            let outer = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            assert_eq!(outer, S_OK);
            let failures = Mutex::new(Vec::new());
            run_with_com(&|f| failures.lock().unwrap().push(f), || Ok(()));
            assert!(failures.lock().unwrap().is_empty());
            // SAFETY: balances `outer` above; if `run_with_com` leaked S_FALSE, COM would stay MTA.
            unsafe { CoUninitialize() };
            assert_thread_com_uninitialized();
        })
        .join()
        .unwrap();

        // 2. Pre-initialized STA -> internal CoInitializeEx returns RPC_E_CHANGED_MODE -> must not
        // call CoUninitialize on the caller's STA apartment.
        std::thread::spawn(|| {
            // SAFETY: balanced by the matching CoUninitialize below.
            let outer = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            assert_eq!(outer, S_OK);
            let failures = Mutex::new(Vec::new());
            run_with_com(&|f| failures.lock().unwrap().push(f), || Ok(()));
            let recorded = failures.lock().unwrap();
            assert_eq!(recorded.len(), 1);
            assert!(matches!(recorded[0], Failure::ComInit(hr) if hr == RPC_E_CHANGED_MODE.0));
            drop(recorded);
            // STA must still be active (MTA probe must fail with RPC_E_CHANGED_MODE).
            // SAFETY: probing current thread apartment mode.
            let mta_probe = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            assert_eq!(mta_probe, RPC_E_CHANGED_MODE);
            // SAFETY: balances `outer` STA init.
            unsafe { CoUninitialize() };
            assert_thread_com_uninitialized();
        })
        .join()
        .unwrap();
    }
}
