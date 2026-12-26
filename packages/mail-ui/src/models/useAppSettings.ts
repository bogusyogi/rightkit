// The settings window itself and the preference sections: reading and appearance, notifications and
// startup, compose defaults, translation and AI.
import { useAppStore } from "../store/index.js";
import { isAutostart, setAiConfig, setAutostart } from "../lib/ipc.js";
import { setPref } from "../lib/preferences.js";
import { playChime } from "../lib/sound.js";
import { mailLabels } from "../lib/host.js";

export function useSettingsView() {
  const tab = useAppStore((s) => s.settingsTab);
  const setTab = useAppStore((s) => s.setSettingsTab);
  const showPro = useAppStore((s) => s.showPro);
  const setView = useAppStore((s) => s.setView);
  return { tab, setTab, showPro, close: () => setView("inbox") };
}

export function useReadingSettings() {
  const expandAll = useAppStore((s) => s.expandAll);
  const setExpandAll = useAppStore((s) => s.setExpandAll);
  const oldestFirst = useAppStore((s) => s.oldestFirst);
  const setOldestFirst = useAppStore((s) => s.setOldestFirst);
  const readingPane = useAppStore((s) => s.readingPane);
  const setReadingPane = useAppStore((s) => s.setReadingPane);
  const multiInbox = useAppStore((s) => s.multiInbox);
  const setMultiInbox = useAppStore((s) => s.setMultiInbox);
  const themeChoice = useAppStore((s) => s.themeChoice);
  const pickTheme = useAppStore((s) => s.pickTheme);
  const density = useAppStore((s) => s.density);
  const setDensity = useAppStore((s) => s.setDensity);
  return {
    expandAll: {
      on: expandAll,
      set(on: boolean) {
        setExpandAll(on);
        setPref("expandAll", on);
      },
    },
    oldestFirst: {
      on: oldestFirst,
      set(on: boolean) {
        setOldestFirst(on);
        setPref("oldestFirst", on);
      },
    },
    readingPane: {
      on: readingPane,
      set(on: boolean) {
        setReadingPane(on);
        setPref("readingPane", on);
      },
    },
    multiInbox: {
      on: multiInbox,
      set(on: boolean) {
        setMultiInbox(on);
        setPref("multiInbox", on);
      },
    },
    /** A theme id, or "auto" to follow the system. */
    theme: { choice: themeChoice, pick: pickTheme },
    density: { value: density, set: setDensity },
  };
}

export function useNotificationSettings() {
  const accounts = useAppStore((s) => s.accounts);
  const autostartOn = useAppStore((s) => s.autostartOn);
  const notifyAccounts = useAppStore((s) => s.notifyAccounts);
  const notifyOn = useAppStore((s) => s.notifyOn);
  const setAutostartOn = useAppStore((s) => s.setAutostartOn);
  const setErr = useAppStore((s) => s.setErr);
  const setNotifyAccounts = useAppStore((s) => s.setNotifyAccounts);
  const setNotifyOn = useAppStore((s) => s.setNotifyOn);
  const setSoundOn = useAppStore((s) => s.setSoundOn);
  const soundOn = useAppStore((s) => s.soundOn);
  return {
    desktop: {
      on: notifyOn,
      set(on: boolean) {
        setNotifyOn(on);
        setPref("notify", on);
      },
    },
    sound: {
      on: soundOn,
      set(on: boolean) {
        setSoundOn(on);
        setPref("sound", on);
        if (on) playChime();
      },
    },
    autostart: {
      on: autostartOn,
      /** Reads the system's answer back; puts the switch back if the change failed. */
      set(on: boolean) {
        setAutostartOn(on);
        setAutostart(on).then(
          () => isAutostart().then(setAutostartOn).catch((err) => setErr(String(err))),
          (err) => {
            setErr(String(err));
            setAutostartOn(!on);
          },
        );
      },
    },
    /** Per-account switches; empty unless notifications are on and there are several accounts. */
    accounts:
      notifyOn && accounts.length > 1
        ? accounts.map((a) => ({
            id: a.id,
            on: notifyAccounts[a.id] !== false,
            set(on: boolean) {
              const next = { ...notifyAccounts, [a.id]: on };
              setNotifyAccounts(next);
              setPref("notifyAccounts", next);
            },
          }))
        : [],
  };
}

export function useComposeDefaults() {
  const activeAccount = useAppStore((s) => s.activeAccount);
  const aliases = useAppStore((s) => s.aliases);
  const defaultAlias = useAppStore((s) => s.defaultAlias);
  const setDefaultAlias = useAppStore((s) => s.setDefaultAlias);
  const setUndoDelay = useAppStore((s) => s.setUndoDelay);
  const undoDelay = useAppStore((s) => s.undoDelay);
  return {
    /** Null until the account's send-as addresses are known. */
    from:
      aliases.length > 0
        ? {
            value: (aliases.some((a) => a.email === defaultAlias) ? defaultAlias : activeAccount) || "",
            options: aliases.map((a) => a.email),
            set(email: string) {
              setDefaultAlias(email);
              setPref("defaultAlias", email);
            },
          }
        : null,
    undoDelay: {
      seconds: undoDelay,
      min: 0,
      max: 30,
      set(value: string | number) {
        const v = Math.max(0, Math.min(30, Number(value) || 0));
        setUndoDelay(v);
        setPref("undoDelay", v);
      },
    },
  };
}

const AI_DEFAULTS = { baseUrl: "https://api.openai.com/v1", model: "gpt-4o-mini" };

export function useAiSettings() {
  const baseUrl = useAppStore((s) => s.aiBaseUrl);
  const model = useAppStore((s) => s.aiModel);
  const setBaseUrl = useAppStore((s) => s.setAiBaseUrl);
  const setModel = useAppStore((s) => s.setAiModel);
  const setErr = useAppStore((s) => s.setErr);
  const showUndo = useAppStore((s) => s.showUndo);
  const translateProvider = useAppStore((s) => s.translateProvider);
  const setTranslateProvider = useAppStore((s) => s.setTranslateProvider);
  return {
    translation: {
      provider: translateProvider === "deepl" ? ("deepl" as const) : ("google" as const),
      setProvider(provider: "google" | "deepl") {
        setTranslateProvider(provider);
        setPref("translateProvider", provider);
      },
    },
    ai: {
      baseUrl,
      setBaseUrl,
      model,
      setModel,
      /** Used for a blank field. */
      defaults: AI_DEFAULTS,
      save: () =>
        setAiConfig(baseUrl.trim() || AI_DEFAULTS.baseUrl, model.trim() || AI_DEFAULTS.model)
          .then(() => showUndo(mailLabels().aiSettingsSaved, [], ""))
          .catch((e) => setErr(String(e))),
    },
  };
}
