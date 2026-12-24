// Accelerator strings as a desktop host stores them ("Ctrl+Shift+V"): split, compare, and record one from the keyboard.
// Imports only `react`.
import { useEffect, useRef, useState } from "react";

export const chordKeys = (chord: string): string[] => (chord === "+" ? ["+"] : chord.split(/\+(?=.)/).filter(Boolean));

export const sameChord = (a: string, b: string): boolean => {
  const norm = (chord: string) => {
    const parts = chordKeys(chord).map((p) => p.toLowerCase());
    const key = parts[parts.length - 1] ?? "";
    return [...parts.slice(0, -1).sort(), key].join("+");
  };
  return norm(a) === norm(b);
};

const KEY_NAMES: Record<string, string> = {
  Space: "Space", Escape: "Esc", Enter: "Enter", Tab: "Tab", Backspace: "Backspace", Delete: "Delete",
  Comma: ",", Period: ".", Slash: "/", Semicolon: ";", Quote: "'", Minus: "-", Equal: "=", Backquote: "`",
  BracketLeft: "[", BracketRight: "]", Backslash: "\\",
  ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right",
  Home: "Home", End: "End", PageUp: "PageUp", PageDown: "PageDown", Insert: "Insert",
};

export type AcceleratorEvent = Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">;

/** The accelerator for a modified key, or null. `meta` is the name written for Command or Windows. */
export function acceleratorFromEvent(event: AcceleratorEvent, meta: string): string | null {
  const code = event.code;
  let key: string | undefined = KEY_NAMES[code];
  if (!key && /^Key[A-Z]$/.test(code)) key = code.slice(3);
  else if (!key && /^Digit[0-9]$/.test(code)) key = code.slice(5);
  else if (!key && /^F([1-9]|1[0-9]|2[0-4])$/.test(code)) key = code;
  if (!key) return null;
  const mods: string[] = [];
  if (event.ctrlKey) mods.push("Ctrl");
  if (event.altKey) mods.push("Alt");
  if (event.shiftKey) mods.push("Shift");
  if (event.metaKey) mods.push(meta);
  if (mods.length === 0) return null;
  return [...mods, key].join("+");
}

/** While `active`, takes every key press: a bare Escape cancels, a modified key is reported. */
export function useAcceleratorCapture(active: boolean, meta: string, onChord: (chord: string) => void, onCancel: () => void): void {
  const latest = useRef({ meta, onChord, onCancel });
  latest.current = { meta, onChord, onCancel };
  useEffect(() => {
    if (!active) return;
    const onKey = (event: KeyboardEvent) => {
      event.preventDefault();
      event.stopPropagation();
      if (event.isComposing) return;
      if (event.code === "Escape" && !event.ctrlKey && !event.altKey && !event.shiftKey && !event.metaKey) {
        latest.current.onCancel();
        return;
      }
      const chord = acceleratorFromEvent(event, latest.current.meta);
      if (chord) latest.current.onChord(chord);
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [active]);
}

/** The shortcuts the system refused, as the dictation host reports them. */
export interface HotkeyConflict {
  shortcuts: string[];
  message: string;
}

export interface ShortcutBinding<Id extends string, Key extends string> {
  id: Id;
  /** The setting that holds a chosen chord; null for a fixed shortcut. */
  key: Key | null;
  fallback: string;
}

/** The saved chord of a shortcut, else its default. */
export const chordOf = <Key extends string>(def: { key: Key | null; fallback: string }, values: Partial<Record<Key, string>> | null): string =>
  (def.key && values?.[def.key]) || def.fallback;

/** Whether a chord of the person's own is saved for a shortcut. */
export const isCustomChord = <Key extends string>(def: { key: Key | null }, values: Partial<Record<Key, string>> | null): boolean =>
  !!def.key && !!values?.[def.key];

export type ShortcutProblem<Id extends string> = { kind: "inUse"; chord: string; by: Id } | { kind: "failed"; reason: unknown };

/** Rebinding a table of shortcuts: which one is recording, refusing a chord another one has, saving, and what went wrong. */
export function useShortcutBindings<Id extends string, Key extends string>({ table, values, meta, save, saved }: {
  table: readonly ShortcutBinding<Id, Key>[];
  values: Partial<Record<Key, string>> | null;
  /** The name of the meta key in a chord. */
  meta: string;
  save(key: Key, chord: string): Promise<unknown>;
  /** Runs after a chord was saved. */
  saved(): void;
}) {
  const [recording, setRecording] = useState<Id | null>(null);
  const [problem, setProblem] = useState<ShortcutProblem<Id> | null>(null);
  const [applying, setApplying] = useState(false);

  const apply = async (key: Key, chord: string) => {
    setProblem(null);
    setApplying(true);
    try {
      await save(key, chord);
      saved();
    } catch (reason) {
      setProblem({ kind: "failed", reason });
    } finally {
      setApplying(false);
    }
  };

  useAcceleratorCapture(
    recording !== null,
    meta,
    (chord) => {
      const def = table.find((d) => d.id === recording);
      setRecording(null);
      if (!def?.key) return;
      const other = table.find((d) => d.id !== def.id && sameChord(chordOf(d, values), chord));
      if (other) setProblem({ kind: "inUse", chord, by: other.id });
      else void apply(def.key, chord);
    },
    () => setRecording(null),
  );

  return {
    recording,
    toggle: (id: Id) => setRecording((current) => (current === id ? null : id)),
    stop: (id: Id) => setRecording((current) => (current === id ? null : current)),
    problem,
    setProblem,
    applying,
    reset: (def: ShortcutBinding<Id, Key>) => { if (def.key) void apply(def.key, def.fallback); },
  };
}
