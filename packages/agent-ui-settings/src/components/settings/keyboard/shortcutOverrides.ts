import { createKeymapStore } from "@rightkit/react-shell";
import { type ShortcutCombo } from "@rightkit/agent-ui-core/lib/shortcuts/bindings";

export let SHORTCUT_OVERRIDES_STORAGE_KEY = "agent-ui.shortcuts.v1";

export let SHORTCUT_OVERRIDES_CHANGED_EVENT = "agent-ui:shortcut-overrides-changed";

export type ShortcutOverrides = Record<string, ShortcutCombo>;

export let keymapStore = createKeymapStore({ storageKey: SHORTCUT_OVERRIDES_STORAGE_KEY });

/** The host names where overrides are saved. Call once, before anything reads them. */
export function configureShortcutOverrides(names: { storageKey: string; changedEvent: string }): void {
  SHORTCUT_OVERRIDES_STORAGE_KEY = names.storageKey;
  SHORTCUT_OVERRIDES_CHANGED_EVENT = names.changedEvent;
  keymapStore = createKeymapStore({ storageKey: names.storageKey });
}

export function readShortcutOverrides(fallback: ShortcutOverrides = {}): ShortcutOverrides {
  const loaded = Object.fromEntries(
    Object.entries(keymapStore.load()).filter((entry): entry is [string, string] => typeof entry[1] === "string"),
  );
  return Object.keys(loaded).length > 0 ? loaded : { ...fallback };
}

export function writeShortcutOverrides(overrides: ShortcutOverrides): void {
  keymapStore.save(overrides);
  if (typeof window !== "undefined") window.dispatchEvent(new Event(SHORTCUT_OVERRIDES_CHANGED_EVENT));
}
