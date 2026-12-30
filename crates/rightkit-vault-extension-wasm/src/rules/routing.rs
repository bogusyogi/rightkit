//! The message rules of the background: which sender may send what, what each message does in each mode, and which popup
//! vault requests are relayed, with which click token.

use serde_json::Value;

/// The extension's own messages.
pub mod types {
    pub const STATE: &str = "popup:state";
    pub const FILL: &str = "popup:fill";
    pub const CARD: &str = "popup:card";
    pub const ADDRESS: &str = "popup:address";
    pub const SAVE: &str = "popup:save";
    pub const DISMISS: &str = "popup:dismiss";
    pub const NEVER: &str = "popup:never";
    pub const VAULT: &str = "popup:vault";
    pub const LOCK: &str = "vault:lock";
    pub const LOCK_STATE: &str = "vault:lockstate";
    pub const DESCRIBE: &str = "vault:describe";
    pub const WRITE: &str = "vault:write";
    pub const FILL_PAGE: &str = "vault:fill";
    pub const CAPTURED: &str = "vault:captured";
}

/// How the app set the background up.
#[derive(Clone, Copy, Debug)]
pub struct Mode {
    /// The page script is injected on a selected fill; otherwise it is static and the worker polls.
    pub gesture: bool,
    /// Gesture mode only: a submitted login is offered when the app says so.
    pub offers: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Sender<'a> {
    pub own_extension: bool,
    pub has_tab: bool,
    pub tab_id: Option<i64>,
    pub frame_id: Option<i64>,
    pub url: Option<&'a str>,
}

impl Sender<'_> {
    fn is_popup(&self, popup_url: &str) -> bool {
        self.own_extension && !self.has_tab && self.url == Some(popup_url)
    }

    fn is_top_frame_content(&self) -> bool {
        self.own_extension
            && self.tab_id.is_some()
            && self.frame_id == Some(0)
            && self.url.is_some()
    }
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Relay,
    State,
    Fill,
    Card,
    Address,
    /// Keep the login the app offered.
    KeepOffer,
    /// Save the capture the person chose to save.
    SaveCaptured,
    Never,
    /// Drop the held login of the tab, where this mode holds any.
    Dismiss {
        holds: bool,
    },
    /// A static page asks for the lock state. With offers no state is left in a page: it is told "open".
    LockStateOpen,
    LockStateAsk,
    Captured,
}

/// What a message does, or the code it is refused with.
pub fn route(
    kind: &str,
    sender: Sender,
    popup_url: &str,
    mode: Mode,
) -> Result<Action, &'static str> {
    use types::*;
    const BAD_SENDER: &str = "bad_sender";
    const BAD: &str = "bad_message";
    let popup = |action: Action| {
        if sender.is_popup(popup_url) {
            Ok(action)
        } else {
            Err(BAD_SENDER)
        }
    };
    let content = |action: Action| {
        if sender.is_top_frame_content() {
            Ok(action)
        } else {
            Err(BAD_SENDER)
        }
    };
    match kind {
        VAULT => popup(Action::Relay),
        STATE => popup(Action::State),
        FILL => popup(Action::Fill),
        CARD => popup(Action::Card),
        ADDRESS => popup(Action::Address),
        SAVE => match (mode.offers, mode.gesture) {
            (true, _) => popup(Action::KeepOffer),
            (false, true) => {
                popup(Action::SaveCaptured)?;
                Err("nothing_to_save")
            }
            (false, false) => popup(Action::SaveCaptured),
        },
        NEVER => {
            popup(Action::Never)?;
            if mode.offers {
                Ok(Action::Never)
            } else {
                Err(BAD)
            }
        }
        DISMISS => popup(Action::Dismiss {
            holds: !mode.gesture || mode.offers,
        }),
        LOCK_STATE => {
            if mode.offers {
                content(Action::LockStateOpen)
            } else if mode.gesture {
                Err(BAD)
            } else {
                content(Action::LockStateAsk)
            }
        }
        CAPTURED => {
            if mode.gesture && !mode.offers {
                Err(BAD)
            } else {
                content(Action::Captured)
            }
        }
        _ => Err(BAD),
    }
}

/// The popup vault requests relayed as they are.
const RELAYED: [&str; 9] = [
    "popup.status",
    "popup.keep_unlocked",
    "popup.unlock",
    "popup.unlock_in_app",
    "popup.lock",
    "popup.search",
    "popup.item",
    "popup.generate",
    "popup.recent",
];
/// The ones that read, copy or change a secret: the app is told about the click first.
const CLICKED: [&str; 6] = [
    "popup.keep_unlocked.set",
    "popup.reveal",
    "popup.totp",
    "popup.save",
    "popup.create",
    "popup.copy",
];

#[derive(Debug, PartialEq)]
pub enum Relay {
    Plain,
    /// A click token is made first, for this item (origin "popup", no document).
    Clicked {
        item_id: Option<Value>,
    },
}

pub fn relay(method: &str, params: &Value) -> Result<Relay, &'static str> {
    if RELAYED.contains(&method) {
        Ok(Relay::Plain)
    } else if CLICKED.contains(&method) {
        // A login not yet made has no id: its token is for "new".
        let item_id = if method == "popup.create" {
            Some(Value::from("new"))
        } else if method == "popup.keep_unlocked.set" {
            Some(Value::from("keep_unlocked"))
        } else {
            params.get("id").cloned()
        };
        Ok(Relay::Clicked { item_id })
    } else {
        Err("bad_message")
    }
}
