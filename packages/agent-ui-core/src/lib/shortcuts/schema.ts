import {
  getShortcutConflict,
  isValidShortcutCombo,
  normalizeCombo,
  parseShortcut,
  UNASSIGNED_SHORTCUT,
  type ShortcutCombo,
  type ShortcutConflict,
} from "./bindings.js";
import { SHORTCUT_SCHEMA } from "./config.js";

export { SHORTCUT_SCHEMA } from "./config.js";

export type ShortcutAction = (typeof SHORTCUT_SCHEMA)[number];
export type ShortcutActionId = ShortcutAction["id"];
export type ShortcutCategory = ShortcutAction["category"];
export type CustomizableShortcutAction = Extract<ShortcutAction, { customizable: true }>;
export type ShortcutBindingConflictKind = ShortcutConflict | "contextual-prefix";
export type ShortcutBindingConflict = {
  action: ShortcutAction;
  kind: ShortcutBindingConflictKind;
};

export function getShortcutAction(id: string): ShortcutAction | undefined {
  return SHORTCUT_SCHEMA.find((action) => action.id === id);
}

export function getCustomizableShortcutActions(): ReadonlyArray<CustomizableShortcutAction> {
  return SHORTCUT_SCHEMA.filter(
    (action): action is CustomizableShortcutAction => action.customizable,
  );
}

/** The words of an action id, as written. */
export function shortcutActionWords(id: string): string {
  return id.split("_").join(" ");
}

/** An action's name read from its id: `new_chat` is "New Chat". */
export function shortcutActionLabel(id: string): string {
  return id.split("_").map((part) => part.charAt(0).toUpperCase() + part.slice(1)).join(" ");
}

/** The actions under each category, in the order given; a category with none is left out. */
export function groupShortcutActions<Category extends string, Action extends { category: string }>(
  actions: readonly Action[],
  categories: readonly Category[],
): { category: Category; actions: Action[] }[] {
  return categories
    .map((category) => ({ category, actions: actions.filter((action) => action.category === category) }))
    .filter((group) => group.actions.length > 0);
}

export function getEffectiveShortcutCombo(
  actionId: string,
  overrides?: Record<string, ShortcutCombo>,
): ShortcutCombo {
  const action = getShortcutAction(actionId);
  if (!action) return "";
  const defaultBinding = action.defaultBinding === UNASSIGNED_SHORTCUT ? "" : action.defaultBinding;
  if (!action.customizable) return defaultBinding;
  const override = overrides?.[actionId];
  if (typeof override === "string") {
    const normalized = normalizeCombo(override);
    if (normalized === UNASSIGNED_SHORTCUT) return "";
    if (isValidShortcutCombo(normalized)) return normalized;
  }
  return defaultBinding;
}

export function getEffectiveShortcutPrefix(
  actionId: string,
  overrides?: Record<string, ShortcutCombo>,
): ShortcutCombo {
  const action = getShortcutAction(actionId);
  if (!action) return "";
  if (!action.customizable) return action.defaultBinding;
  const override = overrides?.[actionId];
  if (typeof override === "string" && override.trim() !== "") {
    const normalized = normalizeCombo(override);
    if (normalized === UNASSIGNED_SHORTCUT) return UNASSIGNED_SHORTCUT;
    const chord = parseShortcut(normalized)?.chords[0];
    if (chord && (chord.modifiers.size > 0 || chord.key)) return normalized;
  }
  return action.defaultBinding;
}

export function getShortcutBindingConflicts(
  actionId: ShortcutActionId,
  combo: ShortcutCombo,
  overrides?: Record<string, ShortcutCombo>,
): ShortcutBindingConflict[] {
  const conflicts: ShortcutBindingConflict[] = [];
  const action = getShortcutAction(actionId);
  if (!action) return conflicts;
  for (const candidate of SHORTCUT_SCHEMA) {
    if (candidate.id === actionId) continue;
    const candidateCombo = "prefixStyle" in candidate && candidate.prefixStyle
      ? getEffectiveShortcutPrefix(candidate.id, overrides)
      : getEffectiveShortcutCombo(candidate.id, overrides);
    const kind = getShortcutConflict(combo, candidateCombo);
    if (kind) conflicts.push({ action: candidate, kind });
  }
  return conflicts;
}
