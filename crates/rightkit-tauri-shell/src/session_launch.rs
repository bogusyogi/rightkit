//! What a resident app's main window does at launch: in the person's own session, in an owner
//! session (which needs the window to exist) and in a hidden one (which takes nothing from the
//! screen). Whether the session is hidden comes from [`crate::lifecycle::qa_hidden`].

use tauri::{AppHandle, Manager, Wry};

use crate::pending_route::PendingRoute;

/// What the process knows about this launch.
pub struct LaunchFacts<'a> {
    /// The main window's label.
    pub label: &'a str,
    /// A tester drives this process.
    pub owner_session: bool,
    /// The process must not listen to the running apps' notices.
    pub test_session: bool,
    /// Started to run with no window.
    pub background: bool,
    /// The page the command line named.
    pub page: Option<String>,
}

/// What only the application can do.
pub struct LaunchHost {
    /// macOS: take the app out of the Dock until a window is shown.
    pub accessory: fn(&AppHandle<Wry>),
    /// Creates the hidden main window of an owner session.
    pub create: fn(&AppHandle<Wry>),
    /// Opens the main window for the person.
    pub open: fn(&AppHandle<Wry>, Option<String>),
    /// Starts listening to the other running apps.
    pub listen: fn(&AppHandle<Wry>),
    /// The hidden window could not be put behind every other window.
    pub bottom_failed: fn(tauri::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Accessory,
    CreateForOwner,
    Behind,
    Reveal,
    Open,
    Listen,
}

fn steps(
    macos: bool,
    owner_session: bool,
    hidden: bool,
    background: bool,
    test_session: bool,
) -> Vec<Step> {
    let mut steps = Vec::new();
    if macos {
        steps.push(Step::Accessory);
    }
    if owner_session {
        steps.push(Step::CreateForOwner);
    }
    if hidden {
        steps.push(if macos { Step::Accessory } else { Step::Behind });
        steps.push(Step::Reveal);
    } else if !background {
        steps.push(Step::Open);
    }
    if !test_session {
        steps.push(Step::Listen);
    }
    steps
}

/// Call from `setup`, on the main thread, with [`PendingRoute`] managed. A hidden session never
/// opens the window for the person: on macOS the app stays out of the Dock, elsewhere the window is
/// put behind the others before it is revealed.
pub fn launch(app: &AppHandle<Wry>, facts: LaunchFacts<'_>, host: &LaunchHost) {
    if facts.owner_session || facts.test_session {
        crate::lifecycle::note_tester();
    }
    for step in steps(
        cfg!(target_os = "macos"),
        facts.owner_session,
        crate::lifecycle::qa_hidden(),
        facts.background,
        facts.test_session,
    ) {
        match step {
            Step::Accessory => (host.accessory)(app),
            Step::CreateForOwner => {
                app.state::<PendingRoute>().created(facts.page.clone());
                (host.create)(app);
            }
            Step::Behind => {
                if let Some(window) = app.get_webview_window(facts.label) {
                    if let Err(error) = window.set_always_on_bottom(true) {
                        (host.bottom_failed)(error);
                    }
                }
            }
            Step::Reveal => crate::windows::reveal(app, Some(facts.label)),
            Step::Open => (host.open)(app, facts.page.clone()),
            Step::Listen => (host.listen)(app),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Step::{Accessory, Behind, CreateForOwner, Listen, Open, Reveal};
    use super::*;

    #[test]
    fn the_person_s_launch_opens_the_window_unless_it_runs_in_the_background() {
        assert_eq!(steps(false, false, false, false, false), [Open, Listen]);
        assert_eq!(steps(false, false, false, true, false), [Listen]);
        assert_eq!(
            steps(true, false, false, false, false),
            [Accessory, Open, Listen]
        );
    }

    #[test]
    fn an_owner_session_creates_the_window_first_and_a_hidden_one_never_opens_it() {
        assert_eq!(
            steps(false, true, false, false, false),
            [CreateForOwner, Open, Listen]
        );
        assert_eq!(
            steps(false, true, true, false, true),
            [CreateForOwner, Behind, Reveal]
        );
        assert_eq!(
            steps(true, true, true, false, false),
            [Accessory, CreateForOwner, Accessory, Reveal, Listen]
        );
    }
}
