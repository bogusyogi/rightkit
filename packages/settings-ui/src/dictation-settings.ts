// The settings blob a `rightkit-dictation-core` host reads and patches: `SettingsBlob` in
// `crates/rightkit-dictation-core/src/settings/blob.rs`, field by field. The unions are the values
// `settings/patch.rs` accepts. Change them together. The blob's flattened extras are only typed where a patch names one.

import { languageOptions } from "./languages.js";

export type SyncProvider = "icloud" | "google" | "off";

export interface DictationSettingsBlob {
  close_behavior?: "minimize" | "quit" | "destroy";
  app_theme?: "auto" | "ember" | "ember-light";
  app_font?: "system" | "hanken" | "inter" | "source-serif" | "geist" | "jetbrains";
  hotkey_toggle?: string;
  hotkey_cancel?: string;
  hotkey_open_hub?: string;
  input_device?: string;
  sound_effects_on?: boolean;
  sound_effects_volume?: number;
  media_ducking_on?: boolean;
  pill_visibility?: "always" | "recording_only";
  asr_backend?: "parakeet" | "parakeet-unified" | "parakeet-tdt" | "parakeet-rnnt" | "rnnt" | "whisper" | "whisper-cli";
  dictation_language?: string;
  transcript_cleanup?: "clean" | "aggressive";
  ai_polish_enabled?: boolean;
  ai_polish_mode?: "app";
  delivery_method?: "paste" | "keystroke";
  screenshot_destination?: "clipboard" | "disk" | "both";
  screenshot_prompt_selected?: boolean;
  cancel_hint_seen?: boolean;
  /** Recomputed from the licence by the host; never patched. */
  is_pro?: boolean;
  audio_conditioning?: boolean;
  diagnostics_enabled?: boolean;
  developer_mode?: boolean;
  sync_provider?: SyncProvider | null;
  asr_compute_profile?: "automatic" | "neural_engine" | "cpu_gpu" | "cpu_only";
  asr_detailed_telemetry?: boolean;
  diagnostic_audio_capture?: boolean;
  diagnostic_unredacted_logs?: boolean;
  streaming_insertion?: boolean;
  history_retention?: "forever" | "7_days" | "30_days" | "90_days" | "1_year";
  auto_update_install?: boolean;
  snippets?: Record<string, string>;
  replacements?: Record<string, string>;
  push_to_talk?: boolean;
  push_to_talk_key?: "lalt" | "ralt" | "rctrl";
  mac_push_to_talk_key?: "ctrl" | "lalt" | "ralt";
  middle_mouse_recording?: boolean;
  onboarding_complete?: boolean;
  onboarding_version?: number;
  legal_acceptance_version?: string;
  legal_accepted_at?: string;
  legal_eligibility_basis?: "individual" | "enterprise";
  legal_material_sha256?: string;
  schema_version?: number;
}

/** The choices a saved blob stands for, with the host's defaults filled in. */
export const dictationChoices = (s: DictationSettingsBlob) => ({
  usesWhisper: s.asr_backend === "whisper" || s.asr_backend === "whisper-cli",
  language: s.dictation_language ?? "auto",
  soundsOn: s.sound_effects_on === true,
  soundVolume: s.sound_effects_volume ?? 50,
  pushToTalk: s.push_to_talk !== false,
  middleMouse: s.middle_mouse_recording !== false,
  aggressiveCleanup: (s.transcript_cleanup ?? "aggressive") === "aggressive",
  polish: s.ai_polish_enabled === true,
  delivery: s.delivery_method ?? "paste",
  screenshots: s.screenshot_destination === "disk" || s.screenshot_destination === "both" ? ("disk" as const) : ("clipboard" as const),
});

/** How long history is kept while nothing is stored. */
export const DEFAULT_HISTORY_RETENTION = "forever";

/** The history retentions on offer, in the order a picker lists them. */
export const HISTORY_RETENTIONS: readonly NonNullable<DictationSettingsBlob["history_retention"]>[] = [
  "forever", "7_days", "30_days", "90_days", "1_year",
];

/** The languages dictation offers to lock Whisper to: every Whisper language but `yue`. */
export const dictationLanguageOptions = () => languageOptions({ exclude: ["yue"] });

/** What the language picker shows: only the multilingual engine takes a choice; the other one detects. */
export const dictationLanguagePick = (choices: { usesWhisper: boolean; language: string }) => ({
  value: choices.usesWhisper ? choices.language : "auto",
  fixed: !choices.usesWhisper,
  /** The value of the "detect the language" entry. */
  detect: choices.usesWhisper ? "multi" : "auto",
});

/** The cleanup mode to save for an advanced-cleanup switch. */
export const transcriptCleanupFor = (aggressive: boolean) => (aggressive ? "aggressive" : "clean");

/** The AI modes a trigger word starts run only with Pro, AI polish switched on and a provider key saved. */
export const smartPolishAvailable = (now: { pro: boolean | null; enabled: boolean; hasKey: boolean }): boolean =>
  now.pro === true && now.enabled && now.hasKey;

/** The push-to-talk key in effect, with the setting that holds it on this platform. */
export const pushToTalkKeyOf = (s: DictationSettingsBlob | null, mac: boolean) =>
  mac
    ? { setting: "mac_push_to_talk_key" as const, key: s?.mac_push_to_talk_key ?? "ctrl" }
    : { setting: "push_to_talk_key" as const, key: s?.push_to_talk_key ?? "ralt" };

export type PushToTalkKey = NonNullable<DictationSettingsBlob["push_to_talk_key"] | DictationSettingsBlob["mac_push_to_talk_key"]>;

/** The keys push to talk can be held on, per platform, in the order a picker lists them. */
export const pushToTalkKeys = (mac: boolean): readonly PushToTalkKey[] =>
  mac ? ["ctrl", "lalt", "ralt"] : ["lalt", "ralt", "rctrl"];

/** The chord each dictation action has until the person records another. `send` has no stored setting. */
export const defaultDictationChords = (mac: boolean) =>
  mac
    ? { toggle: "Fn+Space", send: "Fn+Shift+Space", cancel: "Fn+Esc", hub: "Cmd+," }
    : { toggle: "Ctrl+Shift+V", send: "Ctrl+Alt+Shift+V", cancel: "Ctrl+Esc", hub: "Ctrl+," };

/** AI polish can be switched on only with a saved key; it can always be switched off. */
export const polishSwitchBlocked = (polish: boolean, keySaved: boolean): boolean => !polish && !keySaved;
