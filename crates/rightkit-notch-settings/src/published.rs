//! The rules between the stored settings and what is published about the running app.

use rightkit_app_settings::PermissionRow;
use rightkit_notch_ui::layout::Edge;

use crate::model::{Host, PillSettings};
use crate::words::NotificationChannel;

/// One word for each OS permission a notch app uses.
#[derive(Clone, Copy, Debug)]
pub struct PermissionWords<'a> {
    pub startup: &'a str,
    pub notifications: &'a str,
    pub firewall: &'a str,
}

impl<H: Host> PillSettings<H> {
    /// Takes what the system holds over what the file says. `launch_at_login` is `None` when the
    /// system could not be asked.
    pub fn observe_system(&mut self, screenshot_to_desktop: bool, launch_at_login: Option<bool>) {
        self.screenshot_to_desktop = screenshot_to_desktop;
        if let Some(on) = launch_at_login {
            self.launch_at_login = on;
        }
    }

    /// The edge of the primary monitor; the default edge when there is none.
    pub fn primary_edge(&self, primary: Option<&str>) -> Edge {
        primary.map_or(self.edge_default, |key| self.edge(key))
    }

    /// The OS permission rows: each with its `status` and, while the feature that uses it is on,
    /// what it is needed for.
    pub fn permission_rows<'a>(
        &self,
        status: PermissionWords<'a>,
        need: PermissionWords<'a>,
    ) -> Vec<PermissionRow<'a>> {
        let toasts = self.notification_channel == NotificationChannel::Mac;
        vec![
            PermissionRow {
                id: "startup",
                status: status.startup,
                need: self.launch_at_login.then_some(need.startup),
            },
            PermissionRow {
                id: "notifications",
                status: status.notifications,
                need: toasts.then_some(need.notifications),
            },
            PermissionRow {
                id: "firewall",
                status: status.firewall,
                need: self.nearby_enabled.then_some(need.firewall),
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testhost::Test;

    #[test]
    fn the_system_wins_where_it_answers() {
        let mut s = PillSettings::<Test>::new();
        s.observe_system(true, None);
        assert!(s.screenshot_to_desktop && s.launch_at_login);
        s.observe_system(false, Some(false));
        assert!(!s.screenshot_to_desktop && !s.launch_at_login);
    }

    #[test]
    fn a_permission_is_needed_only_while_its_feature_is_on() {
        let mut s = PillSettings::<Test>::new();
        s.nearby_enabled = false;
        let words = PermissionWords {
            startup: "a",
            notifications: "b",
            firewall: "c",
        };
        let needs: Vec<_> = s
            .permission_rows(words, words)
            .iter()
            .map(|row| row.need)
            .collect();
        assert_eq!(needs, [Some("a"), None, None]);
    }
}
