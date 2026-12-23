import { useEffect, useMemo, useRef } from "react";
import { createShortcutRegistry } from "@rightkit/react-shell";

export interface ShortcutHelpGroup {
  title: string;
  /** `[combo, label]`, the combo in Windows vocabulary ("Ctrl Shift S"). */
  items: [string, string][];
}

// Combos are authored in Windows vocabulary and rendered per-OS (workspace rule: one chord, per-OS
// presentation). The handler itself accepts Ctrl OR Cmd everywhere, so this is purely what we SHOW
// — but showing "Ctrl" to a Mac user is still wrong, because nobody reaches for it there.
// Combos are authored as space-separated Windows vocabulary; convert to a canonical chord and let
// RightKit render it for the current platform.
// Tab cycling is Ctrl+Tab on macOS too: Cmd+Tab is the OS app switcher, which never reaches the page.
const CTRL_CHORD_COMBOS = new Set(["Ctrl Tab", "Ctrl Shift Tab"]);
function comboChord(combo: string): string {
  const ctrl = CTRL_CHORD_COMBOS.has(combo) ? "ctrl" : "mod";
  return combo
    .split(" ")
    .map((key) => (key === "Ctrl" ? ctrl : key.toLowerCase()))
    .join("+");
}

/** A display-only registry: the real bindings live in useGlobalShortcuts, so `run` does nothing. */
function helpRegistry(groups: readonly ShortcutHelpGroup[]) {
  const registry = createShortcutRegistry();
  for (const group of groups) {
    for (const [combo, label] of group.items) {
      registry.register({ id: `help:${combo}`, label, group: group.title, chord: comboChord(combo), run: () => {} });
    }
  }
  return registry;
}

/** The help overlay's registry, and the ref that names its dialog. Both arguments are read once, on mount. */
export function useShortcutHelpModel(groups: readonly ShortcutHelpGroup[], dialogLabel: string) {
  const registry = useMemo(() => helpRegistry(groups), []);
  const host = useRef<HTMLDivElement>(null);
  // Journeys address this dialog as [role="dialog"][aria-label="..."]; the shell
  // names it with aria-labelledby only, so mirror the same text as aria-label.
  useEffect(() => {
    host.current?.querySelector('[role="dialog"]')?.setAttribute("aria-label", dialogLabel);
  }, []);
  return { registry, host };
}
