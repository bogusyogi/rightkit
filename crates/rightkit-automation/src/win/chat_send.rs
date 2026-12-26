//! Put one message into a desktop chat app's composer and press Send, through
//! [`Automation::act`] at the semantic tier only, so the app is never raised. It refuses rather
//! than guesses: one composer, an empty one, the text read back before Send, and the composer
//! read again after it.

use super::WinPlatform;
use crate::engine::{ActOptions, Automation, Guard};
use crate::model::*;
use crate::policy::classify_risk;
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

const LIMITS: Limits = Limits {
    max_depth: 128,
    max_nodes: 5000,
};
const POLL: Duration = Duration::from_millis(400);
const SEND_SEARCH_LEVELS: usize = 8;

/// The app to type into: its lowercase exe name, which the caller's policy must allow, and the
/// name used in reasons.
#[derive(Debug, Clone, Copy)]
pub struct ChatApp<'a> {
    pub exe: &'a str,
    pub label: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendOutcome {
    Sent,
    /// Nothing was sent; the reason says what stopped it.
    NotSent(String),
    /// The message may or may not have been sent.
    Unknown(String),
}

/// The `NotSent` reason when the composer holds text the owner has not sent.
pub(crate) const HOLDS_DRAFT: &str = "the chat's composer already holds a draft";
/// The `NotSent` reason when the owner came back before anything was written.
pub(crate) const OWNER_STARTED: &str = "you started using this computer";

struct Button {
    element: String,
    name: String,
    enabled: bool,
}

struct Composer {
    snapshot: String,
    element: String,
    value: Option<String>,
    send: Option<Button>,
    window: u64,
    title: String,
}

enum Press {
    Sent,
    Unavailable,
    Uncertain,
}

fn options() -> ActOptions {
    ActOptions {
        max_tier: Tier::Semantic,
        guard: Guard::Element,
        ..ActOptions::default()
    }
}

fn normalise(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

fn wait_for<T>(within: Duration, mut find: impl FnMut() -> Option<T>) -> Option<T> {
    let until = Instant::now() + within;
    loop {
        if let Some(found) = find() {
            return Some(found);
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(POLL);
    }
}

fn is_composer(node: &Node) -> bool {
    node.native_role == "UIA_Edit"
        && !node.secure
        && node.enabled != Some(false)
        && node.caps.iter().any(|c| c == "set_value")
        && node.frame.is_some_and(|f| f.w > 60.0 && f.h > 10.0)
}

fn is_send(node: &Node) -> bool {
    node.native_role == "UIA_Button"
        && node.name.as_deref().is_some_and(|name| {
            let name = name.trim().to_lowercase();
            name == "send" || name.starts_with("send message")
        })
}

fn collect<'a>(
    node: &'a Node,
    ancestors: &mut Vec<&'a Node>,
    found: &mut Vec<(&'a Node, Option<&'a Node>)>,
) {
    if is_composer(node) {
        let send = ancestors
            .iter()
            .rev()
            .take(SEND_SEARCH_LEVELS)
            .find_map(|a| a.find(&is_send));
        found.push((node, send));
    }
    ancestors.push(node);
    for child in &node.children {
        collect(child, ancestors, found);
    }
    ancestors.pop();
}

/// The app's top-level windows, largest first.
fn windows(auto: &Automation<WinPlatform>, app: ChatApp<'_>) -> Vec<WindowInfo> {
    let mut found: Vec<WindowInfo> = auto
        .windows(true)
        .into_iter()
        .filter(|w| w.layer == 0 && w.owner == app.exe && w.bounds.w * w.bounds.h > 40_000.0)
        .collect();
    found.sort_by(|a, b| (b.bounds.w * b.bounds.h).total_cmp(&(a.bounds.w * a.bounds.h)));
    found
}

/// Every composer of every window of the app, and how many windows were read.
fn composers(
    auto: &Automation<WinPlatform>,
    app: ChatApp<'_>,
) -> std::result::Result<(usize, Vec<Composer>), String> {
    let windows = windows(auto, app);
    let incomplete = || {
        format!(
            "composer search incomplete: {}'s window tree was too large or could not be read in full",
            app.label
        )
    };
    let mut all = Vec::new();
    for window in &windows {
        let snapshot = auto
            .snapshot(Target::window(window.pid, window.window_id), LIMITS)
            .map_err(|error| format!("{}: {error}", incomplete()))?;
        if snapshot.truncated {
            return Err(incomplete());
        }
        let mut found = Vec::new();
        collect(&snapshot.root, &mut Vec::new(), &mut found);
        all.extend(found.into_iter().map(|(node, send)| {
            let unreadable = node.caps.iter().any(|c| c == "value_unreadable");
            Composer {
                snapshot: snapshot.id.clone(),
                element: node.id.clone(),
                value: (!unreadable).then(|| node.value.clone().unwrap_or_default()),
                send: send.map(|s| Button {
                    element: s.id.clone(),
                    name: s.name.clone().unwrap_or_default(),
                    enabled: s.enabled != Some(false),
                }),
                window: window.window_id,
                title: window.title.clone(),
            }
        }));
    }
    Ok((windows.len(), all))
}

fn find_composer(
    auto: &Automation<WinPlatform>,
    app: ChatApp<'_>,
    chat_name: &str,
) -> std::result::Result<Composer, String> {
    let (window_count, mut all) = composers(auto, app)?;
    if all.len() > 1 {
        return Err(format!(
            "composer ambiguous: {} shows {} composers that take text (split panes or other windows)",
            app.label,
            all.len()
        ));
    }
    let Some(composer) = all.pop() else {
        return Err(format!(
            "composer not found: {} shows no composer that takes text",
            app.label
        ));
    };
    // SAFETY: a plain query.
    let foreground = unsafe { GetForegroundWindow() }.0 as u64;
    if composer.window != foreground && window_count != 1 {
        return Err(format!(
            "composer not found: it is not in the foreground {} window",
            app.label
        ));
    }
    let title = composer.title.trim();
    if !chat_name.is_empty() && !title.is_empty() && !names_chat(title, chat_name) {
        return Err("composer not found: the window title does not name this chat".to_string());
    }
    Ok(composer)
}

/// Whether `title` holds `chat` as whole words: a window of `Bobby` does not name the chat `Bob`.
fn names_chat(title: &str, chat: &str) -> bool {
    let (title, chat) = (title.to_lowercase(), chat.trim().to_lowercase());
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    !chat.is_empty()
        && title.match_indices(&chat).any(|(at, found)| {
            !word(title[..at].chars().next_back())
                && !word(title[at + found.len()..].chars().next())
        })
}

/// The one composer in `window` as it is now.
fn reread(auto: &Automation<WinPlatform>, app: ChatApp<'_>, window: u64) -> Option<Composer> {
    let (_, mut all) = composers(auto, app).ok()?;
    let composer = all.pop()?;
    (all.is_empty() && composer.window == window).then_some(composer)
}

fn read(auto: &Automation<WinPlatform>, app: ChatApp<'_>, window: u64) -> Option<String> {
    reread(auto, app, window)?.value
}

fn set(
    auto: &Automation<WinPlatform>,
    composer: &Composer,
    text: &str,
) -> std::result::Result<(), String> {
    let outcome = auto
        .act(
            &composer.snapshot,
            Some(&composer.element),
            Action::SetValue(text.to_string()),
            &options(),
        )
        .map_err(|error| error.to_string())?;
    match outcome.fresh {
        None => Ok(()),
        Some(_) => Err("the composer changed".to_string()),
    }
}

/// Empties the composer and says whether it then reads as empty.
fn clear(auto: &Automation<WinPlatform>, app: ChatApp<'_>, window: u64) -> bool {
    let Some(composer) = reread(auto, app, window) else {
        return false;
    };
    set(auto, &composer, "").is_ok() && read(auto, app, window).is_some_and(|v| v.trim().is_empty())
}

fn press_send(auto: &Automation<WinPlatform>, app: ChatApp<'_>, window: u64) -> Press {
    wait_for(Duration::from_millis(1200), || {
        let composer = reread(auto, app, window)?;
        let button = composer.send.filter(|b| b.enabled)?;
        let mut options = options();
        options.confirm = classify_risk(&button.name).into_iter().collect();
        match auto.act(
            &composer.snapshot,
            Some(&button.element),
            Action::Press,
            &options,
        ) {
            Ok(outcome) => outcome.fresh.is_none().then_some(Press::Sent),
            Err(Error::Platform(..) | Error::NotFound(_) | Error::FocusMoved { .. }) => {
                Some(Press::Uncertain)
            }
            Err(_) => Some(Press::Unavailable),
        }
    })
    .unwrap_or(Press::Unavailable)
}

/// Types `text` into the composer of the chat `chat_name` and presses Send. `may_type` is asked
/// right before anything is written.
pub fn send_message(
    auto: &Automation<WinPlatform>,
    app: ChatApp<'_>,
    chat_name: &str,
    text: &str,
    may_type: &dyn Fn() -> bool,
) -> SendOutcome {
    let not_sent = |why: String| SendOutcome::NotSent(why);
    let label = app.label;
    let mut why_not = format!("composer not found: {label} shows no composer that takes text");
    let Some(composer) = wait_for(Duration::from_secs(5), || {
        find_composer(auto, app, chat_name)
            .map_err(|why| why_not = why)
            .ok()
    }) else {
        return not_sent(why_not);
    };
    let window = composer.window;
    let Some(current) = composer.value.as_deref() else {
        return not_sent(format!("{label}'s composer could not be read"));
    };
    if !current.trim().is_empty() {
        return not_sent(HOLDS_DRAFT.to_string());
    }
    if !may_type() {
        return not_sent(OWNER_STARTED.to_string());
    }
    if let Err(why) = set(auto, &composer, text) {
        return not_sent(format!(
            "{label} would not take text in its composer ({why})"
        ));
    }
    std::thread::sleep(POLL);
    if read(auto, app, window).is_none_or(|v| normalise(&v) != normalise(text)) {
        clear(auto, app, window);
        return not_sent(format!("{label}'s composer did not keep the text"));
    }
    match press_send(auto, app, window) {
        Press::Unavailable => {
            return not_sent(if clear(auto, app, window) {
                format!("{label}'s send button was not available")
            } else {
                format!(
                    "{label}'s send button was not available (the text is left in the composer as a draft)"
                )
            });
        }
        Press::Uncertain => return settle_after_submit_error(auto, app, window, text),
        Press::Sent => {}
    }
    let until = Instant::now() + Duration::from_secs(4);
    let mut seen = false;
    while Instant::now() < until {
        std::thread::sleep(POLL);
        let Some(value) = read(auto, app, window) else {
            continue;
        };
        if value.trim().is_empty() {
            return SendOutcome::Sent;
        }
        if normalise(&value) != normalise(text) {
            return SendOutcome::Unknown("the composer changed after the send".to_string());
        }
        seen = true;
    }
    if !seen {
        return SendOutcome::Unknown(format!(
            "{label}'s composer could not be read after the send"
        ));
    }
    if read(auto, app, window).is_some_and(|v| normalise(&v) == normalise(text))
        && clear(auto, app, window)
    {
        not_sent(format!(
            "{label} did not send it (the text stayed in the composer)"
        ))
    } else {
        SendOutcome::Unknown(format!("{label}'s composer did not settle after the send"))
    }
}

fn settle_after_submit_error(
    auto: &Automation<WinPlatform>,
    app: ChatApp<'_>,
    window: u64,
    text: &str,
) -> SendOutcome {
    let label = app.label;
    let until = Instant::now() + Duration::from_secs(2);
    let mut holds;
    loop {
        std::thread::sleep(Duration::from_millis(300));
        match read(auto, app, window) {
            Some(value) => {
                if normalise(&value) != normalise(text) {
                    return SendOutcome::Unknown(format!(
                        "{label} may have sent it (the send button reported an error and the composer changed)"
                    ));
                }
                holds = true;
            }
            None => holds = false,
        }
        if Instant::now() >= until {
            break;
        }
    }
    let still = read(auto, app, window).is_some_and(|v| normalise(&v) == normalise(text));
    if !(still && holds) {
        return SendOutcome::Unknown(format!(
            "{label}'s send button reported an error and the composer could not be read afterwards"
        ));
    }
    if clear(auto, app, window) {
        SendOutcome::NotSent(format!(
            "{label}'s send button reported an error and the text stayed in the composer"
        ))
    } else {
        SendOutcome::Unknown(format!(
            "{label}'s send button reported an error and the text could not be taken back out"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::names_chat;

    #[test]
    fn a_title_names_a_chat_by_whole_words() {
        for title in ["Bob", "(2) bob - Chat", "Chat with Bob"] {
            assert!(names_chat(title, "Bob"), "{title}");
        }
        for title in ["Bobby", "Jacob", "Bob2", ""] {
            assert!(!names_chat(title, "Bob"), "{title}");
        }
        assert!(names_chat("Bobby and Bob", "Bob"));
        assert!(!names_chat("anything", " "));
    }
}
