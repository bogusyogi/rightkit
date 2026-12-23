import { createShortcutRegistry, type ShortcutDef, type ShortcutRegistry } from "@rightkit/react-shell";
import { toRightKitChord } from "./bindings.js";
import { getEffectiveShortcutCombo, getShortcutAction, SHORTCUT_SCHEMA } from "./schema.js";

export const rightKitShortcuts: ShortcutRegistry = createShortcutRegistry({ sequenceTimeout: 3000 });

export type HostShortcutDef = Omit<ShortcutDef, "chord" | "group"> & {
  /** Schema id (default chord comes from the shortcut schema) or a fixed shell id with an explicit `chord`. */
  chord?: string;
  group?: string;
  repeat?: boolean;
};

/**
 * Registers one binding. the host app bindings fire while typing (no typing-target guard), so `allowInInput`
 * defaults to true. Returns the unregister function.
 */
export function registerShortcut(def: HostShortcutDef, registry: ShortcutRegistry = rightKitShortcuts): () => void {
  const { repeat = false, run, ...rest } = def;
  const action = getShortcutAction(def.id);
  const schemaChord = action ? toRightKitChord(action.defaultBinding) : null;
  return registry.register({
    allowInInput: true,
    allowDefaultPrevented: true,
    rebindable: action?.customizable === true,
    group: "General",
    ...rest,
    run: (event) => (event.repeat && !repeat ? false : run(event)),
    chord: def.chord ?? (schemaChord ? [schemaChord] : []),
  });
}

export function syncShortcutBindings(
  overrides: Record<string, string> | undefined,
  registry: ShortcutRegistry = rightKitShortcuts,
): void {
  const next: Record<string, string | null> = {};
  for (const action of SHORTCUT_SCHEMA) {
    if ("prefixStyle" in action && action.prefixStyle) continue;
    const effective = toRightKitChord(getEffectiveShortcutCombo(action.id, overrides));
    if (effective !== toRightKitChord(action.defaultBinding)) next[action.id] = effective;
  }
  if (JSON.stringify(next) !== JSON.stringify(registry.overrides())) registry.setOverrides(next);
}

export function cancelPendingShortcut(registry: ShortcutRegistry = rightKitShortcuts): void {
  if (registry.isSuspended()) return;
  registry.suspend();
  registry.resume();
}
