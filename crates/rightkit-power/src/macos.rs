//! macOS: sleep, wake and session active or inactive from NSWorkspace, screen lock from the distributed notification
//! center, Low Power Mode from NSProcessInfo, and App Nap activities.
//!
//! The observers are registered with no queue, so each block runs on the thread that posts the
//! notification (the main thread for NSWorkspace). The tokens are removed when the reader drops.

#![allow(unsafe_code)]

use std::ptr::NonNull;
use std::sync::Arc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::sel;
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceSessionDidBecomeActiveNotification,
    NSWorkspaceSessionDidResignActiveNotification, NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{
    NSActivityOptions, NSDistributedNotificationCenter, NSNotification, NSNotificationCenter,
    NSNotificationName, NSObjectProtocol, NSProcessInfo, NSString,
};

use crate::{Ack, Event, Shared};

const SCREEN_LOCKED: &str = "com.apple.screenIsLocked";
const SCREEN_UNLOCKED: &str = "com.apple.screenIsUnlocked";

/// One registration: the center it was added to and the token `removeObserver:` takes.
type Observer = (
    Retained<NSNotificationCenter>,
    Retained<ProtocolObject<dyn NSObjectProtocol>>,
);

/// The registered observers, for as long as the `Power` lives.
pub(crate) struct Reader {
    observers: Vec<Observer>,
}

// SAFETY: the notification centers are thread-safe and the tokens are opaque objects only ever
// handed back to `removeObserver:` once, in `drop`; retaining and releasing is atomic.
#[allow(unsafe_code)]
unsafe impl Send for Reader {}
// SAFETY: as above; a shared reference gives no access to the centers or tokens.
#[allow(unsafe_code)]
unsafe impl Sync for Reader {}

impl Reader {
    pub(crate) fn start(shared: Arc<Shared>) -> Result<Self, String> {
        read_low_power(&shared);
        let mut reader = Reader {
            observers: Vec::new(),
        };

        let workspace = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: the two statics are Apple's published notification names.
        let (will_sleep, did_wake) = unsafe {
            (
                NSWorkspaceWillSleepNotification,
                NSWorkspaceDidWakeNotification,
            )
        };
        reader.observe(&workspace, will_sleep, Arc::clone(&shared), |shared| {
            shared.begin_suspending();
            shared.push(Event::Suspending(Ack::default()));
        });
        reader.observe(&workspace, did_wake, Arc::clone(&shared), |shared| {
            shared.push(Event::Resumed);
        });
        // The user's session left or returned to the console (fast user switching). These are
        // posted on the workspace's own center, not the distributed one.
        // SAFETY: the two statics are Apple's published notification names.
        let (resign_active, become_active) = unsafe {
            (
                NSWorkspaceSessionDidResignActiveNotification,
                NSWorkspaceSessionDidBecomeActiveNotification,
            )
        };
        reader.observe(&workspace, resign_active, Arc::clone(&shared), |shared| {
            shared.push(Event::SessionInactive);
        });
        reader.observe(&workspace, become_active, Arc::clone(&shared), |shared| {
            shared.push(Event::SessionActive);
        });

        let distributed: Retained<NSNotificationCenter> =
            Retained::into_super(NSDistributedNotificationCenter::defaultCenter());
        let locked = NSString::from_str(SCREEN_LOCKED);
        let unlocked = NSString::from_str(SCREEN_UNLOCKED);
        reader.observe(&distributed, &locked, Arc::clone(&shared), |shared| {
            shared.update(|conditions| conditions.locked = true);
            shared.push(Event::Locked);
        });
        reader.observe(&distributed, &unlocked, shared, |shared| {
            shared.update(|conditions| conditions.locked = false);
            shared.push(Event::Unlocked);
        });
        Ok(reader)
    }

    /// Registering an observer cannot fail, so a started reader is a complete one.
    pub(crate) fn is_complete(&self) -> bool {
        !self.observers.is_empty()
    }

    fn observe(
        &mut self,
        center: &Retained<NSNotificationCenter>,
        name: &NSNotificationName,
        shared: Arc<Shared>,
        on_notification: impl Fn(&Shared) + 'static,
    ) {
        let block = RcBlock::new(move |_notification: NonNull<NSNotification>| {
            on_notification(&shared);
        });
        // SAFETY: `name` is a notification name, the sender filter and queue are absent, and the
        // block only touches the `Arc<Shared>` it owns, which is thread-safe, so running it on
        // the posting thread is sound.
        #[allow(unsafe_code)]
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
        self.observers.push((Retained::clone(center), token));
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        for (center, token) in self.observers.drain(..) {
            let observer: &AnyObject = (*token).as_ref();
            // SAFETY: `token` was returned by `addObserverForName:object:queue:usingBlock:` on
            // `center` and is removed exactly once, here.
            #[allow(unsafe_code)]
            unsafe {
                center.removeObserver(observer)
            };
        }
    }
}

const ACCESSIBILITY_CHANGED: &str = "com.apple.accessibility.api";

pub struct AccessibilityWatch {
    observer: Observer,
}

// SAFETY: the distributed center is thread-safe and the token is an opaque object only ever handed
// back to `removeObserver:` once, in `drop`; retaining and releasing is atomic.
unsafe impl Send for AccessibilityWatch {}
// SAFETY: as above; a shared reference gives no access to the center or token.
unsafe impl Sync for AccessibilityWatch {}

impl AccessibilityWatch {
    pub fn start(on_change: impl Fn() + Send + Sync + 'static) -> Self {
        let center: Retained<NSNotificationCenter> =
            Retained::into_super(NSDistributedNotificationCenter::defaultCenter());
        let name = NSString::from_str(ACCESSIBILITY_CHANGED);
        let block = RcBlock::new(move |_notification: NonNull<NSNotification>| {
            on_change();
        });
        // SAFETY: the name is a plain string, the sender filter and queue are absent, and the block
        // only calls the `Send + Sync` hook it owns, so running it on the posting thread is sound.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(&*name), None, None, &block)
        };
        Self {
            observer: (center, token),
        }
    }
}

impl Drop for AccessibilityWatch {
    fn drop(&mut self) {
        let observer: &AnyObject = (*self.observer.1).as_ref();
        // SAFETY: `token` was returned by `addObserverForName:object:queue:usingBlock:` on `center`
        // and is removed exactly once, here.
        unsafe { self.observer.0.removeObserver(observer) };
    }
}

/// Reads Low Power Mode. It arrived in macOS 12, where asking an older system would raise an
/// exception, so the selector is checked first.
pub(crate) fn read_low_power(shared: &Shared) {
    let info = NSProcessInfo::processInfo();
    if !info.respondsToSelector(sel!(isLowPowerModeEnabled)) {
        return;
    }
    let saver = info.isLowPowerModeEnabled();
    shared.update(|conditions| conditions.saver = saver);
}

/// An `NSProcessInfo` activity, ended when dropped.
pub(crate) struct Activity(Retained<ProtocolObject<dyn NSObjectProtocol>>);

// SAFETY: the token is an opaque object only ever handed back to `endActivity:`, once, in
// `drop`. NSProcessInfo is thread-safe and retain and release are atomic, so the token may be
// ended and released on any thread.
#[allow(unsafe_code)]
unsafe impl Send for Activity {}
// SAFETY: as above; a shared reference gives no access to the token.
#[allow(unsafe_code)]
unsafe impl Sync for Activity {}

impl Activity {
    pub(crate) fn begin(reason: &str) -> Self {
        Self(
            NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                NSActivityOptions::UserInitiatedAllowingIdleSystemSleep,
                &NSString::from_str(reason),
            ),
        )
    }
}

impl Drop for Activity {
    fn drop(&mut self) {
        // SAFETY: the token came from `beginActivityWithOptions:reason:` and is ended exactly
        // once, here, before its reference is released.
        #[allow(unsafe_code)]
        unsafe {
            NSProcessInfo::processInfo().endActivity(&self.0)
        };
    }
}
