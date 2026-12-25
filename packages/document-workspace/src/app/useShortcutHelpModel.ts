import { useEffect, useMemo, useRef } from "react";
import { createShortcutRegistry } from "@rightkit/react-shell";
import { shownChord, type DocumentShortcut } from "./shortcuts.js";

export interface ShortcutHelpGroup {
  title: string;
  /** `[action, label]`; the keys come from the shared table. */
  items: [DocumentShortcut, string][];
}

/** A display-only registry: the real bindings live in useGlobalShortcuts, so `run` does nothing. */
function helpRegistry(groups: readonly ShortcutHelpGroup[]) {
  const registry = createShortcutRegistry();
  for (const group of groups) {
    for (const [action, label] of group.items) {
      registry.register({ id: `help:${action}`, label, group: group.title, chord: shownChord(action), run: () => {} });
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
