// Accelerator strings as a desktop host stores them ("Ctrl+Shift+V"): split, compare, and record one from the keyboard.
// Imports only `react`.
import { useEffect, useRef } from "react";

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
