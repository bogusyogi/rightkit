//! The notices a companion program posts to the window process beside it, under the application's
//! reverse-DNS prefix: show or select a section, restart the child, a changed state and, on
//! Windows, quit.

use tauri::{AppHandle, Wry};

use crate::carry_on::CarryOn;

/// What one application's window process does with each notice.
#[derive(Clone, Copy)]
pub struct HubNotices {
    pub prefix: &'static str,
    pub sections: &'static [&'static str],
    /// The label of the main window.
    pub window: &'static str,
    /// The renderer event that switches an open window to a section.
    pub section_event: &'static str,
    /// The renderer event for a changed companion state.
    pub state_event: &'static str,
    /// Opens the main window on a section.
    pub show: fn(&AppHandle<Wry>, Option<String>),
    pub restart: fn(),
    pub carry_on: CarryOn,
    /// Posts a name to the companion (macOS).
    pub post: fn(&str),
    /// Starts a waiting thread (Windows).
    pub spawn: fn(&str, Box<dyn FnOnce() + Send>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    Show(&'static str),
    Select(&'static str),
    State,
    /// Only macOS posts it.
    #[cfg(any(target_os = "macos", test))]
    Restart,
}

impl HubNotices {
    fn name(&self, rest: &str) -> String {
        format!("{}.{rest}", self.prefix)
    }

    fn show_name(&self, section: &str) -> String {
        self.name(&format!("hub.show.{section}"))
    }

    fn select_name(&self, section: &str) -> String {
        self.name(&format!("hub.select.{section}"))
    }

    /// In the order they are looked at.
    #[cfg(any(target_os = "macos", test))]
    fn darwin_names(&self) -> Vec<(String, Notice)> {
        let shows = self
            .sections
            .iter()
            .map(|section| (self.show_name(section), Notice::Show(section)));
        let selects = self
            .sections
            .iter()
            .map(|section| (self.select_name(section), Notice::Select(section)));
        shows
            .chain([
                (self.name("notch.state"), Notice::State),
                (self.name("hub.membrane.restart"), Notice::Restart),
            ])
            .chain(selects)
            .collect()
    }

    /// The section names, waited on together.
    #[cfg(any(windows, test))]
    fn section_names(&self) -> Vec<(String, Notice)> {
        self.sections
            .iter()
            .flat_map(|section| {
                [
                    (self.show_name(section), Notice::Show(section)),
                    (self.select_name(section), Notice::Select(section)),
                ]
            })
            .collect()
    }

    #[cfg(any(windows, target_os = "macos"))]
    fn act(&self, app: &AppHandle<Wry>, notice: Notice) {
        match notice {
            Notice::Show(section) => (self.show)(app, Some(section.to_string())),
            Notice::Select(section) => {
                self.carry_on
                    .emit(app, self.section_event, section.to_string())
            }
            Notice::State => self.carry_on.emit(app, self.state_event, String::new()),
            #[cfg(any(target_os = "macos", test))]
            Notice::Restart => (self.restart)(),
        }
    }

    /// Takes the companion's notices for the life of the process. On macOS the companion is also
    /// told when the window shows and hides.
    #[cfg(target_os = "macos")]
    pub fn watch(self, app: AppHandle<Wry>) {
        std::thread::spawn(move || {
            crate::darwin_notices::watch(
                &app,
                self.window,
                self.darwin_names(),
                |visible| {
                    (self.post)(&self.name(if visible { "hub.visible" } else { "hub.hidden" }));
                },
                |notice| self.act(&app, *notice),
            );
        });
    }

    #[cfg(windows)]
    pub fn watch(self, app: AppHandle<Wry>) {
        let notices = crate::windows_notices::Notices { spawn: self.spawn };
        let handle = app.clone();
        notices.watch("hub-notch-events", self.section_names(), move |notice| {
            self.act(&handle, *notice)
        });
        notices.on(
            "hub-membrane-restart",
            &self.name("hub.membrane.restart"),
            self.restart,
        );
        let handle = app.clone();
        notices.on(
            "hub-quit",
            &self.name(&format!("hub.quit.{}", std::process::id())),
            move || handle.exit(0),
        );
        let handle = app.clone();
        notices.on_while_window_visible(
            "hub-notch-state",
            &self.name("notch.state"),
            2000,
            &handle,
            self.window,
            move || self.act(&app, Notice::State),
        );
    }

    /// Asks the process already running to show `section`.
    #[cfg(windows)]
    pub fn ask_running(&self, section: &str) {
        crate::windows_notices::post_when_there(
            &self.show_name(section),
            50,
            std::time::Duration::from_millis(100),
        );
    }

    #[cfg(not(windows))]
    pub fn ask_running(&self, section: &str) {
        (self.post)(&self.show_name(section));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTICES: HubNotices = HubNotices {
        prefix: "dev.example",
        sections: &["one", "two"],
        window: "main",
        section_event: "section",
        state_event: "state",
        show: |_, _| {},
        restart: || {},
        carry_on: CarryOn(|_, _| {}),
        post: |_| {},
        spawn: |_, _| {},
    };

    fn names(list: Vec<(String, Notice)>) -> Vec<String> {
        list.into_iter().map(|(name, _)| name).collect()
    }

    #[test]
    fn every_name_the_companion_posts_is_watched_under_the_prefix() {
        assert_eq!(
            names(NOTICES.darwin_names()),
            [
                "dev.example.hub.show.one",
                "dev.example.hub.show.two",
                "dev.example.notch.state",
                "dev.example.hub.membrane.restart",
                "dev.example.hub.select.one",
                "dev.example.hub.select.two",
            ]
        );
        assert_eq!(
            NOTICES.section_names()[..2],
            [
                ("dev.example.hub.show.one".to_string(), Notice::Show("one")),
                (
                    "dev.example.hub.select.one".to_string(),
                    Notice::Select("one")
                ),
            ]
        );
    }
}
