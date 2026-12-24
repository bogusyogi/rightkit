//! What a settings command does to the settings as a whole, the rings it can name, and which
//! settings move the docked windows.

use std::collections::BTreeMap;

use rightkit_app_settings::{SettingsChange, insert_after, save_order, set_shown};
use rightkit_notch_ui::placement::PlacementInputs;

use crate::apply::SetHost;
use crate::model::{Host, PillSettings};
use crate::words::{MonitorSetting, Word};

/// The most rings the profiles, or the other accounts, add.
const MAX_GROUP_GAUGES: usize = 16;

/// `base` with the profiles' rings and then the other accounts' rings after Claude's. `accounts`
/// is `None` while the other accounts are not shown.
pub fn gauge_roster<T: Clone>(
    base: impl IntoIterator<Item = T>,
    id: impl Fn(&T) -> &str,
    profiles: Vec<T>,
    accounts: Option<Vec<T>>,
) -> Vec<T> {
    insert_after(
        base,
        |row| id(row) == "claude",
        &[profiles, accounts.unwrap_or_default()],
        MAX_GROUP_GAUGES,
    )
}

impl<H: Host> PillSettings<H> {
    /// Applies a command's change. `gauges` gives the ids of the rings there are, and is asked
    /// only by a change that names one. False is a change that is not accepted.
    pub fn apply_change(
        &mut self,
        change: SettingsChange<'_>,
        gauges: impl FnOnce() -> Vec<String>,
        host: &impl SetHost,
    ) -> bool {
        match change {
            SettingsChange::Set(set) => {
                set.is_some_and(|(key, value)| self.apply_set(key, value, host))
            }
            SettingsChange::Connect(row) => row.is_some_and(|(wanted, on)| {
                let known = gauges();
                let known: Vec<&str> = known.iter().map(String::as_str).collect();
                set_shown(&mut self.hidden_providers, &known, wanted, on)
            }),
            SettingsChange::Order(ids) => {
                if let Some(ids) = ids {
                    let known = gauges();
                    let known: Vec<&str> = known.iter().map(String::as_str).collect();
                    save_order(&mut self.provider_order, &known, ids);
                }
                ids.is_some()
            }
            SettingsChange::ResetPosition => {
                self.positions.clear();
                true
            }
        }
    }

    /// The settings that move the docked windows.
    pub fn placement_inputs(
        &self,
    ) -> PlacementInputs<'_, BTreeMap<String, u16>, BTreeMap<String, MonitorSetting>> {
        PlacementInputs {
            edges: &self.edges,
            edge_default: self.edge_default,
            positions: &self.positions,
            monitors: &self.monitors,
            folds: self.folds,
            visible: self.visible,
            size: self.notch_size.as_str(),
            shows_readings: self.switch("showsNotchReadings"),
            hidden_providers: &self.hidden_providers,
            shows_all_accounts: self.switch("claudeShowAllAccounts"),
            provider_order: &self.provider_order,
            custom_scale_on: self.custom_scale_on,
            custom_scale_milli: self.custom_scale_milli,
            accent: self.accent_color.as_str(),
            watch_limit_milli: self.watch_limit_milli,
            critical_limit_milli: self.critical_limit_milli,
            language: <H::Language as Word>::as_str(self.language),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Arg;
    use crate::testhost::Test;

    fn rings() -> Vec<String> {
        vec!["claude".to_string(), "codex".to_string()]
    }

    fn unasked() -> Vec<String> {
        vec!["asked".to_string()]
    }

    #[test]
    fn each_change_lands_in_its_own_setting() {
        let mut s = PillSettings::<Test>::new();
        let on = Arg::Bool(false);
        assert!(s.apply_change(SettingsChange::Set(Some(("visible", &on))), unasked, &Test));
        assert!(!s.visible);
        let hide = SettingsChange::Connect(Some(("claude", false)));
        assert!(s.apply_change(hide, rings, &Test));
        assert_eq!(s.hidden_providers, ["claude"]);
        let last = SettingsChange::Connect(Some(("codex", false)));
        assert!(!s.apply_change(last, rings, &Test));
        let order = ["codex".to_string(), "gone".to_string()];
        assert!(s.apply_change(SettingsChange::Order(Some(&order)), rings, &Test));
        assert_eq!(s.provider_order, ["codex"]);
        s.set_position("display", 100);
        assert!(s.apply_change(SettingsChange::ResetPosition, unasked, &Test));
        assert!(s.positions.is_empty());
    }

    #[test]
    fn a_change_that_lacks_what_it_needs_is_not_accepted() {
        let mut s = PillSettings::<Test>::new();
        for change in [
            SettingsChange::Set(None),
            SettingsChange::Connect(None),
            SettingsChange::Order(None),
        ] {
            assert!(!s.apply_change(change, unasked, &Test));
        }
        assert_eq!(s, PillSettings::<Test>::new());
    }

    #[test]
    fn only_a_setting_that_moves_the_windows_changes_the_placement() {
        let before = PillSettings::<Test>::new();
        let mut next = before.clone();
        next.mute_claude_alerts = true;
        assert!(next.placement_inputs() == before.placement_inputs());
        next.folds = !next.folds;
        assert!(next.placement_inputs() != before.placement_inputs());
    }

    #[test]
    fn the_extra_rings_follow_claude_and_are_capped() {
        let base = ["claude", "codex"].map(str::to_string);
        let profiles = vec!["p".to_string()];
        let accounts = vec!["a".to_string(); 20];
        let all = gauge_roster(base.clone(), String::as_str, profiles, Some(accounts));
        assert_eq!(all.len(), 2 + 1 + 16);
        assert_eq!(all[..3], ["claude", "p", "a"]);
        assert_eq!(all.last().map(String::as_str), Some("codex"));
        let plain = gauge_roster(base, String::as_str, Vec::new(), None);
        assert_eq!(plain, ["claude", "codex"]);
    }
}
