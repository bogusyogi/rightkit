// The state of a keyboard launcher's editable lists: the saved configuration read into a draft, what has been edited,
// the rule for saving, the add lines, the alias being typed, the hotkey being recorded, and the clash rules for aliases
// and hotkeys. The host stores the lists, owns the platform, the example values and every word; the page that draws the
// lists lives in the host.
import { useEffect, useState } from "react";
import { useNativeShortcutCapture } from "@rightkit/react-shell/react";

export interface LauncherAliasLabels {
  aliasNeedsNameAndAlias: string;
  aliasFormat: string;
  aliasTaken: string;
}

/** The names of the modifier keys, as a hotkey is shown. */
export interface HotkeyNameLabels {
  keyControl: string;
  keyOption: string;
  keyShift: string;
  keyCommand: string;
}

export interface LauncherConfig {
  pinnedApps: string[];
  fileFolders: string[];
  appHotkeys: { path: string; hotkey: string }[];
  quicklinks: { name: string; keyword: string; template: string }[];
  snippets: { name: string; keyword: string; body: string }[];
  commands: { name: string; keyword: string; command: string; hotkey: string }[];
  notesEnabled: boolean;
  shortcutAliases: ShortcutAlias[];
  shortcutHotkeys: ShortcutHotkey[];
}

export interface ShortcutHotkey {
  shortcut: string;
  hotkey: string;
}

export interface ShortcutAlias {
  shortcut: string;
  alias: string;
}

/** The shortcut that already has this hotkey, other than `shortcut` itself; null when the hotkey is free. */
export function hotkeyTakenBy(list: ShortcutHotkey[], shortcut: string, hotkey: string): string | null {
  if (!hotkey) return null;
  return list.find((h) => h.shortcut !== shortcut && h.hotkey === hotkey)?.shortcut ?? null;
}

/** The problem with the alias at `index`, or null when it is usable. */
export function aliasProblem(t: LauncherAliasLabels, list: ShortcutAlias[], index: number): string | null {
  const shortcut = list[index].shortcut.trim();
  const alias = list[index].alias.trim();
  if (!shortcut || !alias) return t.aliasNeedsNameAndAlias;
  if (!/^[A-Za-z0-9]{1,16}$/.test(alias)) return t.aliasFormat;
  const taken = list.some((other, j) => j !== index && other.alias.trim().toLowerCase() === alias.toLowerCase());
  return taken ? t.aliasTaken : null;
}

const blank = (): LauncherConfig => ({
  pinnedApps: [],
  fileFolders: [],
  appHotkeys: [],
  quicklinks: [],
  snippets: [],
  commands: [],
  notesEnabled: true,
  shortcutAliases: [],
  shortcutHotkeys: [],
});

/** The saved configuration as the host stores it: JSON text, with defaults for what is missing. */
export function parseLauncherConfig(raw: unknown): LauncherConfig {
  if (typeof raw !== "string" || raw === "") return blank();
  try {
    const parsed = JSON.parse(raw) as Partial<LauncherConfig>;
    return {
      pinnedApps: parsed.pinnedApps ?? [],
      fileFolders: parsed.fileFolders ?? [],
      appHotkeys: parsed.appHotkeys ?? [],
      quicklinks: parsed.quicklinks ?? [],
      snippets: parsed.snippets ?? [],
      commands: parsed.commands ?? [],
      notesEnabled: parsed.notesEnabled ?? true,
      shortcutAliases: parsed.shortcutAliases ?? [],
      shortcutHotkeys: parsed.shortcutHotkeys ?? [],
    };
  } catch {
    return blank();
  }
}

/** A stored hotkey as it is read: modifier names spelt out, single keys in capitals. */
export function hotkeyText(t: HotkeyNameLabels, raw: string): string {
  const names: Record<string, string> = {
    ctrl: t.keyControl,
    opt: t.keyOption,
    shift: t.keyShift,
    cmd: t.keyCommand,
  };
  return raw.split("+").map((p) => names[p] ?? (p.length === 1 ? p.toUpperCase() : p[0].toUpperCase() + p.slice(1))).join(" ");
}

/** The list without the entry at `index`. */
export function removeAt<T>(list: T[], index: number): T[] {
  return list.filter((_, i) => i !== index);
}

type EditedList = "appHotkeys" | "quicklinks" | "snippets" | "commands" | "shortcutAliases";

/** The configuration with some fields of one entry changed. */
export function withEntry<K extends EditedList>(config: LauncherConfig, list: K, index: number, patch: Partial<LauncherConfig[K][number]>): LauncherConfig {
  const entries = config[list] as LauncherConfig[K][number][];
  return { ...config, [list]: entries.map((entry, i) => (i === index ? { ...entry, ...patch } : entry)) };
}

const BLANK_ENTRIES = {
  appHotkeys: { path: "", hotkey: "" },
  quicklinks: { name: "", keyword: "", template: "" },
  snippets: { name: "", keyword: "", body: "" },
  commands: { name: "", keyword: "", command: "", hotkey: "" },
};

/** The configuration with an empty entry at the end of one list. */
export const withBlankEntry = (config: LauncherConfig, list: keyof typeof BLANK_ENTRIES): LauncherConfig =>
  ({ ...config, [list]: [...config[list], { ...BLANK_ENTRIES[list] }] });

/** The shortcuts the hotkey list offers: the host's names first, then any others the saved hotkeys name. */
export function hotkeyNames(shortcutNames: string[], list: ShortcutHotkey[]): string[] {
  const names = [...shortcutNames];
  list.forEach((h) => { if (!names.includes(h.shortcut)) names.push(h.shortcut); });
  return names;
}

/** The hotkey of `name` in the list, or an empty text when it has none. */
export function hotkeyOf(list: ShortcutHotkey[], name: string): string {
  return list.find((h) => h.shortcut === name)?.hotkey ?? "";
}

/** The list with `name` set to `next`; an empty `next` removes the hotkey. */
export function withHotkey(list: ShortcutHotkey[], name: string, next: string): ShortcutHotkey[] {
  return [
    ...list.filter((h) => h.shortcut !== name),
    ...(next ? [{ shortcut: name, hotkey: next }] : []),
  ];
}

/** The configuration as a save hands it on. */
const asSaved = (draft: LauncherConfig): LauncherConfig => ({
  ...draft,
  shortcutAliases: draft.shortcutAliases.map((a) => ({ shortcut: a.shortcut.trim(), alias: a.alias.trim() })),
});

/** One text for one value: keys sorted at every depth, so a host's key order does not matter. */
const canonical = (config: LauncherConfig) =>
  JSON.stringify(config, (_, value: unknown) =>
    value && typeof value === "object" && !Array.isArray(value)
      ? Object.fromEntries(Object.entries(value).sort(([a], [b]) => (a < b ? -1 : 1)))
      : value,
  );

/** A draft that holds nothing of its own: the saved configuration. */
const savedDraft = (raw: string) => ({
  draft: parseLauncherConfig(raw),
  dirty: false,
  sent: [] as string[],
  outsideChanged: false,
  warned: false,
});

/**
 * The draft of the lists: the saved configuration until something is edited, the rule for saving, and the save.
 * Unsaved edits are never replaced. When the saved configuration changes under them, `outsideChanged` is true, the
 * next `save` only says so (returns false) and the one after it overwrites; `reload` takes the saved copy instead.
 */
export function useLauncherDraft(raw: unknown, onSave: (next: LauncherConfig) => void, labels: LauncherAliasLabels) {
  const key = typeof raw === "string" ? raw : "";
  // `sent` is what the Saves still in flight handed on; a copy equal to one of them is that Save arriving.
  const [{ draft, dirty, outsideChanged, warned }, setState] = useState(() => savedDraft(key));
  useEffect(() => {
    setState((state) => {
      if (!state.dirty) return savedDraft(key);
      const saved = canonical(parseLauncherConfig(key));
      const at = state.sent.lastIndexOf(saved);
      if (at < 0) return { ...state, outsideChanged: true, warned: false };
      const sent = state.sent.slice(at + 1);
      if (sent.length === 0 && canonical(asSaved(state.draft)) === saved) return savedDraft(key);
      return { ...state, sent, outsideChanged: false, warned: false };
    });
  }, [key]);
  const edit = (next: LauncherConfig) => setState((state) => ({ ...state, draft: next, dirty: true }));
  /** Saving waits until the edited aliases and hotkeys are free of clashes. */
  const saveBlocked = !dirty
    || draft.shortcutAliases.some((_, i) => aliasProblem(labels, draft.shortcutAliases, i) !== null)
    || draft.shortcutHotkeys.some((h) => hotkeyTakenBy(draft.shortcutHotkeys, h.shortcut, h.hotkey) !== null);
  const save = (): boolean => {
    if (outsideChanged && !warned) {
      setState((state) => ({ ...state, warned: true }));
      return false;
    }
    const next = asSaved(draft);
    setState((state) => ({ ...state, sent: [...state.sent, canonical(next)], outsideChanged: false, warned: false }));
    onSave(next);
    return true;
  };
  const reload = () => setState(savedDraft(key));
  return { draft, edit, dirty, saveBlocked, save, outsideChanged, reload };
}

/** The text of an add line: what is typed, and the add that hands it on and clears the line. */
export function useAddLine(onAdd: (value: string) => void) {
  const [text, setText] = useState("");
  const add = () => {
    const value = text.trim();
    if (!value) return;
    onAdd(value);
    setText("");
  };
  return { text, setText, empty: !text.trim(), add };
}

/** The alias being added: the shortcut and alias typed, the problem with them as a new entry, and the add. */
export function useAliasAdd(existing: ShortcutAlias[], onAdd: (value: ShortcutAlias) => void, labels: LauncherAliasLabels) {
  const [shortcut, setShortcut] = useState("");
  const [alias, setAlias] = useState("");
  const candidate = [...existing, { shortcut, alias }];
  const typed = shortcut.trim() !== "" || alias.trim() !== "";
  const problem = typed ? aliasProblem(labels, candidate, candidate.length - 1) : null;
  const add = () => {
    if (problem !== null || !typed) return;
    onAdd({ shortcut: shortcut.trim(), alias: alias.trim() });
    setShortcut("");
    setAlias("");
  };
  return { shortcut, setShortcut, alias, setAlias, problem, blocked: problem !== null || !typed, add };
}

/** A hotkey recorded from the keyboard: the recording starts and stops with the toggle, and the first chord is handed on. */
export function useHotkeyRecorder(onChange: (hotkey: string) => void) {
  const [recording, setRecording] = useState(false);
  useNativeShortcutCapture({
    active: recording,
    alt: "opt",
    meta: "cmd",
    backspace: "delete",
    onRecord: (shortcut) => {
      onChange(shortcut);
      setRecording(false);
    },
    onCancel: () => setRecording(false),
  });
  return { recording, toggle: () => setRecording(!recording) };
}
