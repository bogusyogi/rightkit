//! Optional auto-lock: with the app lock on and a time chosen, lock after that long without input,
//! and when the computer sleeps, the screen locks or the session is switched away. Idle time comes
//! from `rightkit-presence`, sleep and lock from `rightkit-power`; locking is the engine's lock
//! flow, which needs no verification.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::Duration;

use rightkit_app_lock::flow::{self, LockTransport};
use rightkit_app_lock::{AppLockState, AppLockStatus};
use rightkit_mail_engine::engine::{EngineTransport, LOCK_STATUS};
use rightkit_power::{Event, Power};
use rightkit_presence::activity::idle_duration;
use tauri::{AppHandle, Emitter};

use crate::app_lock::{methods, EngineLock};

/// Tells the window that the lock closed without its asking; the payload is the new status.
const AUTO_LOCKED_EVENT: &str = "rightkit-mail://auto-locked";
/// How often the idle time is read while auto-lock is on.
const CHECK: Duration = Duration::from_secs(15);

enum Message {
    /// Minutes without input before locking; `0` turns auto-lock off.
    Minutes(u32),
    /// The power reader has events queued.
    Power,
}

/// The handle of the watching thread.
pub(crate) struct AutoLock(Sender<Message>);

impl AutoLock {
    /// Off until the window hands over the saved choice.
    pub(crate) fn start(
        app: AppHandle,
        transport: Arc<dyn EngineTransport>,
    ) -> std::io::Result<Self> {
        let (send, receive) = std::sync::mpsc::channel();
        let wake = send.clone();
        std::thread::Builder::new()
            .name("auto-lock".into())
            .spawn(move || watch(&app, &*transport, &receive, &wake))?;
        Ok(Self(send))
    }
}

#[tauri::command]
pub fn set_auto_lock(auto: tauri::State<'_, AutoLock>, minutes: u32) -> Result<(), String> {
    auto.0
        .send(Message::Minutes(minutes))
        .map_err(|_| "auto-lock is not running".to_string())
}

fn watch(
    app: &AppHandle,
    transport: &dyn EngineTransport,
    receive: &Receiver<Message>,
    wake: &Sender<Message>,
) {
    let mut minutes = 0u32;
    let mut power: Option<Power> = None;
    loop {
        let message = if minutes == 0 {
            receive.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            receive.recv_timeout(CHECK)
        };
        match message {
            Ok(Message::Minutes(chosen)) => {
                minutes = chosen;
                if minutes == 0 {
                    power = None;
                } else if power.is_none() {
                    let wake = wake.clone();
                    power = Some(Power::spawn(move || {
                        if wake.send(Message::Power).is_err() {
                            rightkit_mail_engine::write_perf_diag("auto_lock_wake_dropped");
                        }
                    }));
                }
            }
            Ok(Message::Power) | Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if minutes == 0 {
            continue;
        }
        let events = power.as_ref().map(Power::events).unwrap_or_default();
        let away = events.iter().any(|event| {
            matches!(
                event,
                Event::Suspending(_) | Event::Locked | Event::SessionInactive
            )
        });
        let limit = Duration::from_secs(u64::from(minutes) * 60);
        if away || idle_duration().is_some_and(|idle| idle >= limit) {
            lock(app, transport);
        }
        // Windows holds sleep back briefly for this answer.
        for event in &events {
            if let Event::Suspending(ack) = event {
                ack.done();
            }
        }
    }
}

/// Lock only an app whose lock is on and open.
fn lock(app: &AppHandle, transport: &dyn EngineTransport) {
    let engine = EngineLock(transport);
    let open = engine
        .call(LOCK_STATUS, serde_json::json!({}))
        .ok()
        .and_then(|v| serde_json::from_value::<AppLockStatus>(v).ok())
        .is_some_and(|s| s.enabled && s.state == AppLockState::Unlocked);
    if !open {
        return;
    }
    match flow::lock(&engine, &methods()) {
        Ok(status) => {
            if let Err(e) = app.emit(AUTO_LOCKED_EVENT, status) {
                rightkit_mail_engine::write_perf_diag(&format!("auto_lock_emit_failed reason={e}"));
            }
        }
        Err(e) => rightkit_mail_engine::write_perf_diag(&format!("auto_lock_failed reason={e}")),
    }
}
