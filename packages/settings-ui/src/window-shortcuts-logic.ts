// Recording a global shortcut, and the shapes behind window habits: the window-move shortcuts by group and the apps
// that quit when their last window closes.
import { useState } from "react";
import { useNativeShortcutCapture, type NativeShortcutCaptureOptions } from "@rightkit/react-shell/react";
import { subSettingsShown } from "./rows-logic.js";

/** How the platform's modifiers and Backspace are recorded. */
export type ShortcutModifiers = Pick<NativeShortcutCaptureOptions, "alt" | "meta" | "backspace">;

export interface WindowShortcutState {
  id: string;
  title: string;
  group: string;
  groupTitle: string;
  shortcut: string;
  display: string;
  default: string;
  error: string;
}

export interface WindowManagementState {
  enabled: boolean;
  actions: WindowShortcutState[];
  /** The display sleep shortcut, `display.sleep`; absent from a host without it. */
  displayOff?: { shortcut: string; display: string; error: string };
}

export interface AppReference {
  id: string;
  name: string;
}

/** `target` is what is being recorded for, or `null` while nothing is. */
export function useChordRecorder<T>(modifiers: ShortcutModifiers, onRecord: (shortcut: string, target: T) => void) {
  const [target, setTarget] = useState<T | null>(null);
  useNativeShortcutCapture({
    ...modifiers,
    active: target !== null,
    onRecord: (shortcut) => {
      if (target !== null) onRecord(shortcut, target);
      setTarget(null);
    },
    onCancel: () => setTarget(null),
  });
  return { target, setTarget };
}

/** How a window-management group stands: its shortcuts show while it is on or a search runs, and it warns when it is on
 * without the accessibility permission. */
export function windowManagementView(setting: unknown, accessibility: boolean, searching: boolean): { on: boolean; shown: boolean; needsAccessibility: boolean } {
  const on = Boolean(setting);
  return { on, shown: subSettingsShown(on, searching), needsAccessibility: on && !accessibility };
}

/** The actions under their groups, in the order the host lists them. */
export function groupWindowActions(actions: WindowShortcutState[]): [string, { title: string; items: WindowShortcutState[] }][] {
  const groups = new Map<string, { title: string; items: WindowShortcutState[] }>();
  for (const action of actions) {
    const group = groups.get(action.group) ?? { title: action.groupTitle, items: [] };
    group.items.push(action);
    groups.set(action.group, group);
  }
  return [...groups.entries()];
}

/** What a reset of the shortcuts writes: the Windows host keeps them as a list, the others as a map. */
export const shortcutsReset = (windows: boolean): [] | Record<string, never> => (windows ? [] : {});

/** What a shortcut's switch writes: off clears, on restores the default, and `null` means there is none, so record one. */
export const switchedShortcut = (action: WindowShortcutState, on: boolean): string | null =>
  !on ? "" : action.default || null;

export const addableApps = (running: AppReference[], listed: AppReference[]): AppReference[] =>
  running.filter((a) => !listed.some((l) => l.id === a.id));

/** A saved list of app ids, for a host that does not report the apps' names. */
export const savedApps = (raw: unknown): AppReference[] =>
  Array.isArray(raw) ? raw.filter((id): id is string => typeof id === "string").map((id) => ({ id, name: id })) : [];
