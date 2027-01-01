//! freedesktop notifications over D-Bus (`org.freedesktop.Notifications`, through `zbus`). Replace uses
//! the server's notification id, which a map keeps per key. No action buttons, no badge, no per-app
//! permission.

use std::collections::HashMap;
use std::sync::Mutex;

use zbus::blocking::Connection;
use zbus::zvariant::Value;

use crate::{Capabilities, Delivered, Error, Notification, Permission};

const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const INTERFACE: &str = "org.freedesktop.Notifications";
/// `expire_timeout` that leaves the duration to the server.
const SERVER_TIMEOUT: i32 = -1;

/// The arguments of `Notify`, signature `susssasa{sv}i`: app name, replaced id (0 for a new one), icon,
/// summary, body, actions, hints, expire timeout.
type NotifyArgs<'a> = (
    &'a str,
    u32,
    &'a str,
    &'a str,
    &'a str,
    Vec<&'a str>,
    HashMap<&'a str, Value<'a>>,
    i32,
);

/// One notification on screen. Its connection stays open as long as the entry: some servers drop a
/// notification when the sender leaves the bus.
struct Shown {
    connection: Connection,
    id: u32,
    app_id: String,
}

static SHOWN: Mutex<Option<HashMap<String, Shown>>> = Mutex::new(None);

fn notify_args<'a>(
    app_id: &'a str,
    replaces_id: u32,
    title: &'a str,
    body: &'a str,
) -> NotifyArgs<'a> {
    (
        app_id,
        replaces_id,
        "",
        title,
        body,
        Vec::new(),
        HashMap::new(),
        SERVER_TIMEOUT,
    )
}

/// Calls `Notify` and returns the server's id for the notification.
fn notify(connection: &Connection, args: &NotifyArgs<'_>) -> zbus::Result<u32> {
    let reply = connection.call_method(Some(SERVICE), PATH, Some(INTERFACE), "Notify", args)?;
    let id = reply.body().deserialize()?;
    Ok(id)
}

fn close_notification(shown: &Shown) {
    // A failed withdraw is ignored: the server may already have removed the notification.
    let _ = shown.connection.call_method(
        Some(SERVICE),
        PATH,
        Some(INTERFACE),
        "CloseNotification",
        &shown.id,
    );
}

pub(crate) fn capabilities() -> Capabilities {
    Capabilities {
        actions: false,
        activation: false,
        replace: true,
        close: true,
        permission: false,
        badge: false,
        delivered: false,
    }
}

pub(crate) fn permission() -> Result<Permission, Error> {
    Ok(Permission::Unsupported)
}

pub(crate) fn request_permission() -> Result<Permission, Error> {
    Ok(Permission::Unsupported)
}

pub(crate) fn activation_registered() {}

pub(crate) fn post(app_id: &str, key: &str, notification: &Notification) -> Result<(), Error> {
    let mut guard = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
    let shown = guard.get_or_insert_with(HashMap::new);
    let title = &notification.title;
    let body = &notification.body;
    if let Some(current) = shown.get_mut(key) {
        let args = notify_args(&current.app_id, current.id, title, body);
        // The notification stays on screen when an in-place update fails; the post is not an error.
        if let Ok(id) = notify(&current.connection, &args) {
            current.id = id;
        }
        return Ok(());
    }
    let show_error = |e: zbus::Error| Error::Backend(format!("show notification: {e}"));
    let connection = Connection::session().map_err(show_error)?;
    let id = notify(&connection, &notify_args(app_id, 0, title, body)).map_err(show_error)?;
    let app_id = app_id.to_owned();
    shown.insert(
        key.to_owned(),
        Shown {
            connection,
            id,
            app_id,
        },
    );
    Ok(())
}

pub(crate) fn close(_app_id: &str, key: &str) -> Result<(), Error> {
    let removed = SHOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|m| m.remove(key));
    if let Some(shown) = removed {
        close_notification(&shown);
    }
    Ok(())
}

pub(crate) fn set_badge(_app_id: &str, _count: u32) -> Result<(), Error> {
    Err(Error::Unsupported("Linux has no notification badge".into()))
}

/// Closes every notification this process shows. The freedesktop service offers no read-back of other
/// processes' notifications.
pub(crate) fn close_all(_app_id: &str) -> Result<(), Error> {
    let removed: Vec<Shown> = SHOWN
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .map(|m| m.drain().map(|(_, shown)| shown).collect())
        .unwrap_or_default();
    for shown in removed {
        close_notification(&shown);
    }
    Ok(())
}

/// The freedesktop service has no read-back.
pub(crate) fn delivered(_app_id: &str) -> Result<Vec<Delivered>, Error> {
    Ok(Vec::new())
}

#[cfg(test)]
mod tests {
    use zbus::zvariant::OwnedValue;
    use zbus::Message;

    use super::*;

    type Sent = (
        String,
        u32,
        String,
        String,
        String,
        Vec<String>,
        HashMap<String, OwnedValue>,
        i32,
    );

    fn notify_message(args: &NotifyArgs<'_>) -> Message {
        Message::method_call(PATH, "Notify")
            .and_then(|m| m.destination(SERVICE))
            .and_then(|m| m.interface(INTERFACE))
            .and_then(|m| m.build(args))
            .expect("Notify message")
    }

    #[test]
    fn notify_has_the_freedesktop_signature() {
        let message = notify_message(&notify_args("com.example.app", 0, "Title", "Body"));
        let body = message.body();
        assert_eq!(body.signature().to_string_no_parens(), "susssasa{sv}i");
    }

    #[test]
    fn notify_carries_title_and_body_with_no_icon_actions_or_hints() {
        let message = notify_message(&notify_args("com.example.app", 0, "Title", "Two\nlines"));
        let (app, replaces, icon, summary, body, actions, hints, timeout): Sent =
            message.body().deserialize().expect("Notify arguments");
        assert_eq!(app, "com.example.app");
        assert_eq!(replaces, 0);
        assert_eq!(icon, "");
        assert_eq!(summary, "Title");
        assert_eq!(body, "Two\nlines");
        assert!(actions.is_empty());
        assert!(hints.is_empty());
        assert_eq!(timeout, -1);
    }

    #[test]
    fn notify_replaces_the_shown_id() {
        let message = notify_message(&notify_args("com.example.app", 41, "Title", ""));
        let sent: Sent = message.body().deserialize().expect("Notify arguments");
        assert_eq!(sent.1, 41);
    }

    #[test]
    #[ignore = "needs a session bus with a notification daemon; run it with --ignored"]
    fn shows_replaces_and_closes_on_a_notification_daemon() {
        let key = "rightkit.test.linux";
        let first = Notification::new("RightKit test").body("first");
        post("rightkit.test", key, &first).expect("show");
        let shown_id = || {
            let guard = SHOWN.lock().unwrap_or_else(|e| e.into_inner());
            guard.as_ref().and_then(|m| m.get(key)).map(|s| s.id)
        };
        let id = shown_id();
        assert!(id.is_some_and(|id| id != 0));
        let second = Notification::new("RightKit test").body("second");
        post("rightkit.test", key, &second).expect("replace");
        assert_eq!(shown_id(), id);
        close("rightkit.test", key).expect("close");
        assert_eq!(shown_id(), None);
    }
}
