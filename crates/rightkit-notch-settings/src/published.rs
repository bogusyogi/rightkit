//! The rules between the stored settings and what is published about the running app.

use rightkit_app_settings::fields::visibility_word;
use rightkit_app_settings::{Members, PermissionRow};
use rightkit_notch_ui::layout::Edge;

use crate::model::{Host, PillSettings};
use crate::words::{
    FOLLOW_ACTIVE_WINDOW, NotificationChannel, SCREENSHOT_TIMERS, WEB_SEARCH_ENGINES,
    WHEEL_CONFLICT_ANSWERS, Word,
};

/// One word for each OS permission a notch app uses.
#[derive(Clone, Copy, Debug)]
pub struct PermissionWords<'a> {
    pub startup: &'a str,
    pub notifications: &'a str,
    pub firewall: &'a str,
}

/// What publishing the settings takes from the host: what it knows of this run, and the values
/// an unset setting is published as.
#[derive(Clone, Debug)]
pub struct PublishedContext<'a> {
    /// The settings file can be written.
    pub writable: bool,
    /// The primary display's key.
    pub primary: Option<&'a str>,
    /// The tools the wheel can offer.
    pub wheel_offered: &'a [&'a str],
    pub device_link_relay_url: &'a str,
    pub device_link_relay_admission: &'a str,
    pub device_mesh_mailbox: &'a str,
    pub agent_route: &'a str,
    pub send_default_device: &'a str,
    /// The sound that plays for each of [`PillSettings::SOUND_KEYS`].
    pub sound_names: [String; 4],
    /// The ask target in force.
    pub launcher_ask_target: &'a str,
    /// The folders left out of the file index while the person has chosen none.
    pub file_index_excludes: &'a [&'a str],
}

impl<H: Host> PillSettings<H> {
    /// Writes each setting under its published name.
    pub fn write_published(&self, out: &mut Members<'_>, context: &PublishedContext<'_>) {
        let flags: [(&str, bool); 15] = [
            ("launchAtLogin", self.launch_at_login),
            ("autoUpdateCheck", self.auto_update_check),
            ("nearbyEnabled", self.nearby_enabled),
            ("announceUsageReset", self.announce_usage_reset),
            ("announceSessionLimitReached", self.announce_session_limit),
            ("announceWeeklyLimitReached", self.announce_weekly_limit),
            ("mac_shortcuts", self.mac_shortcuts),
            ("screenshot_shortcuts", self.screenshot_shortcuts),
            ("screenshot_to_desktop", self.screenshot_to_desktop),
            ("installer_auto", self.installer_auto),
            ("folds", self.folds),
            ("visible", self.visible),
            ("mute_claude_alerts", self.mute_claude_alerts),
            ("mute_codex_alerts", self.mute_codex_alerts),
            ("settingsWritable", context.writable),
        ];
        for (name, value) in flags {
            out.value(name, value);
        }
        for (name, _) in H::DEFAULTS.switches {
            out.value(name, self.switch(name));
        }
        out.list("toolsOff", &self.tools_off);
        out.list("convAutoQuitApps", &self.auto_quit_apps);
        out.list("wheelTools", self.wheel_tools());
        out.list("wheelToolsOffered", context.wheel_offered);
        out.optional("nearbyAlias", self.nearby_alias.as_deref());
        out.optional("nearbySaveFolder", self.nearby_save_folder.as_deref());
        out.optional("agentCliPath", self.agent_cli_path.as_deref());
        out.text_or(
            "deviceLinkRelayUrl",
            self.device_link_relay_url.as_deref(),
            context.device_link_relay_url,
        );
        out.text_or(
            "deviceLinkRelayAdmission",
            self.device_link_relay_admission.as_deref(),
            context.device_link_relay_admission,
        );
        out.text_or(
            "deviceMeshMailbox",
            self.device_mesh_mailbox.as_deref(),
            context.device_mesh_mailbox,
        );
        out.text_or(
            "agentRoute",
            self.agent_route.as_deref(),
            context.agent_route,
        );
        out.text_or(
            "sendDefaultDevice",
            self.send_default_device.as_deref(),
            context.send_default_device,
        );
        out.value("cadence_seconds", self.cadence_seconds);
        out.text("notchVisibility", visibility_word(self.visible, self.folds));
        out.text("notchEdge", self.primary_edge(context.primary).as_str());
        out.text("notchScope", self.notch_scope.as_str());
        out.text_or(
            "displayPreference",
            self.display_preference.as_deref(),
            FOLLOW_ACTIVE_WINDOW,
        );
        out.text("notchSize", self.notch_size.as_str());
        out.value("usesCustomNotchScale", self.custom_scale_on);
        out.per_mille("customNotchScale", self.custom_scale_milli);
        out.text("notchSurfaceStyle", self.notch_surface_style.as_str());
        out.text("language", <H::Language as Word>::as_str(self.language));
        out.text("resetTimeFormat", self.reset_time_format.as_str());
        out.text("weeklyRing", self.weekly_ring.as_str());
        out.text("peekDuration", self.peek_duration.as_str());
        out.text("notificationChannel", self.notification_channel.as_str());
        out.text("launcherConfig", &self.launcher_config);
        out.text("launcherHotkey", self.launcher_hotkey.as_str());
        out.text_or(
            "launcherHotkeyConflict",
            self.launcher_hotkey_conflict.as_deref(),
            "",
        );
        out.text_or(
            "clipboardHotkeyConflict",
            self.clipboard_hotkey_conflict.as_deref(),
            "",
        );
        out.text_or(
            "settingsHotkeyConflict",
            self.settings_hotkey_conflict.as_deref(),
            "",
        );
        out.word_or(
            "wheelMiddleClickConflict",
            &self.wheel_middle_click_conflict,
            WHEEL_CONFLICT_ANSWERS[0],
        );
        out.list("wheelMiddleClickConflictOptions", WHEEL_CONFLICT_ANSWERS);
        out.word_or(
            "screenshotTimer",
            &self.screenshot_timer,
            SCREENSHOT_TIMERS[0],
        );
        out.list("screenshotTimerOptions", SCREENSHOT_TIMERS);
        for ((key, _), name) in Self::SOUND_KEYS.iter().zip(&context.sound_names) {
            out.text(key, name);
        }
        out.word_or(
            "launcherWebSearchEngine",
            &self.launcher_web_engine,
            WEB_SEARCH_ENGINES[0],
        );
        out.text("launcherAskTarget", context.launcher_ask_target);
        let clip = &self.clipboard;
        out.text("clipboardHotkey", clip.hotkey());
        out.text("clipboardCardSize", clip.card_size());
        out.text("clipboardStripPlacement", clip.placement());
        out.text("clipboardPasteMode", clip.paste_mode());
        out.value("clipboardMaxItems", clip.max_items);
        out.value("clipboardMaxMB", clip.max_mb);
        out.value("clipboardMaxAgeDays", clip.max_age_days);
        out.value("clipboardScreenshotHours", clip.screenshot_hours);
        let remote = &self.remote;
        for (key, ids) in [
            ("remoteRoots", &remote.roots),
            ("remoteChatRead", &remote.chat_read),
            ("remoteBlockedApps", &remote.blocked_apps),
            ("remoteFormFillStanding", &remote.form_fill_standing),
            ("remoteFormFillProfile", &remote.form_fill_profile),
            ("remoteFormFillLoginManagers", &remote.login_managers),
            ("remoteTermAllow", &remote.term_allow),
            ("remoteTermDeny", &remote.term_deny),
            ("assistantQuietHours", &remote.assistant_quiet_hours),
        ] {
            out.list(key, ids);
        }
        out.value("remoteReadMaxBytes", remote.read_max_bytes);
        out.value("remoteFindMaxResults", remote.find_max_results);
        out.value("remoteChatReadMaxTurns", remote.chat_read_max_turns);
        out.value("remoteChatReadMaxBytes", remote.chat_read_max_bytes);
        out.value("remoteImageMaxBytes", remote.image_max_bytes);
        out.value("remoteDocsMaxBytes", remote.docs_max_bytes);
        out.value("chatUnlockMinutes", remote.chat_unlock_minutes);
        out.value(
            "remoteFormFillPaymentsAutoCapCents",
            remote.payments_auto_cap_cents,
        );
        out.value(
            "remoteFormFillPaymentsMonthCapCents",
            remote.payments_month_cap_cents,
        );
        out.text("devicePhoneRead", remote.phone_read);
        out.text("devicePhoneSend", remote.phone_send);
        out.value("devicePhoneReceiveTtlMinutes", remote.phone_ttl_minutes);
        out.text("ownerCheck", remote.owner_check);
        out.text("agentForegroundMode", remote.agent_foreground_mode);
        out.value("agentForegroundSeconds", remote.agent_foreground_seconds);
        out.value(
            "agentForegroundIdleSeconds",
            remote.agent_foreground_idle_seconds,
        );
        out.value(
            "assistantRecentInputSeconds",
            remote.assistant_recent_input_seconds,
        );
        out.value(
            "assistantEscalateSeconds",
            remote.assistant_escalate_seconds,
        );
        out.value(
            "assistantModelCallsPerDay",
            remote.assistant_model_calls_per_day,
        );
        out.value("hubFileIndexWholeDisk", remote.file_index_whole_disk);
        out.list("hubFileIndexVolumes", &remote.file_index_volumes);
        match &remote.file_index_excludes {
            Some(excludes) => out.list("hubFileIndexExcludes", excludes),
            None => out.list("hubFileIndexExcludes", context.file_index_excludes),
        }
        let hub = &self.hub;
        out.value("hubWatchdogCpuPercent", hub.cpu_percent);
        out.value("hubWatchdogMinutes", hub.minutes);
        out.value("hubWatchdogFootprintMb", hub.footprint_mb);
        out.value("hubWatchdogThreads", hub.threads);
        out.value("hubWatchdogWriteMbPerHour", hub.write_mb_per_hour);
        out.value("engineMemoryCapMb", hub.engine_memory_cap_mb);
        out.value("membraneMemoryCapMb", hub.membrane_memory_cap_mb);
        out.list("clipboardExcludedApps", clip.excluded());
        out.list("clipboardShiftPasteApps", clip.shift_paste());
        out.text("accentColor", self.accent_color.as_str());
        out.text("colorTransitionStyle", self.color_transition_style.as_str());
        out.per_mille("watchLimit", self.watch_limit_milli);
        out.per_mille("criticalLimit", self.critical_limit_milli);
        out.object("edges", |edges| {
            for (key, edge) in &self.edges {
                edges.text(key, edge.as_str());
            }
        });
    }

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
    use rightkit_app_settings::NotchState;

    fn published(s: &PillSettings<Test>) -> serde_json::Value {
        let context = PublishedContext {
            writable: true,
            primary: Some("display"),
            wheel_offered: &["snip"],
            device_link_relay_url: "url",
            device_link_relay_admission: "off",
            device_mesh_mailbox: "",
            agent_route: "route",
            send_default_device: "",
            sound_names: ["a", "b", "c", "d"].map(str::to_string),
            launcher_ask_target: "off",
            file_index_excludes: &["target"],
        };
        let state = NotchState {
            product: "",
            platform: "",
            version: "",
            displays: Vec::new(),
            accounts: Vec::new(),
            gauges: Vec::new(),
            provider_order: Vec::new(),
            permissions: Vec::new(),
            launcher_status: None,
            launcher_status_problem: false,
            clipboard_count: 0,
            clipboard_bytes: 0,
            clipboard_status: "",
            screenshot_status: "",
            membrane: "",
            membrane_binary: None,
            engine_service: "",
            hub_process: "",
            drive_alert_id: None,
            window_management: "{}",
            auto_quit_apps: Vec::new(),
            running_apps: Vec::new(),
            settings_hotkey: "{}",
            updates: "{}",
            system: "{}",
        };
        let json = state.to_json(|out| s.write_published(out, &context), |_| {});
        let document: serde_json::Value = serde_json::from_str(&json).unwrap();
        document["settings"].clone()
    }

    #[test]
    fn an_unset_setting_is_published_as_the_hosts_value() {
        let mut s = PillSettings::<Test>::new();
        let unset = published(&s);
        assert_eq!(unset["deviceLinkRelayUrl"], "url");
        assert_eq!(unset["agentRoute"], "route");
        assert_eq!(unset["sessionBlockedSoundName"], "d");
        assert_eq!(unset["hubFileIndexExcludes"], serde_json::json!(["target"]));
        assert_eq!(unset["screenshotTimer"], "off");
        assert_eq!(unset["clipboardPasteMode"], "paste");
        assert_eq!(unset["settingsWritable"], true);
        s.agent_route = Some("own".to_string());
        s.remote.file_index_excludes = Some(Vec::new());
        let set = published(&s);
        assert_eq!(set["agentRoute"], "own");
        assert_eq!(set["hubFileIndexExcludes"], serde_json::json!([]));
    }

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
