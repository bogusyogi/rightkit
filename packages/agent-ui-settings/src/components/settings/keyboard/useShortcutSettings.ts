import { useEffect, useMemo, useState } from "react";
import {
  getCustomizableShortcutActions,
  getEffectiveShortcutCombo,
  getEffectiveShortcutPrefix,
  type CustomizableShortcutAction,
  type ShortcutActionId,
} from "@rightkit/agent-ui-core/lib/shortcuts/schema";
import {
  formatShortcutForDisplay,
  UNASSIGNED_SHORTCUT,
  type ShortcutCombo,
} from "@rightkit/agent-ui-core/lib/shortcuts/bindings";
import { SHORTCUT_OVERRIDES_STORAGE_KEY, type ShortcutOverrides, readShortcutOverrides, writeShortcutOverrides } from "./shortcutOverrides.js";

export interface UseShortcutSettingsOptions {
  initialOverrides?: ShortcutOverrides;
  onOverridesChange?: (overrides: ShortcutOverrides) => void;
}

export function useShortcutSettings({ initialOverrides = {}, onOverridesChange }: UseShortcutSettingsOptions) {
  const [shortcutOverrides, setShortcutOverrides] = useState<ShortcutOverrides>(() =>
    readShortcutOverrides(initialOverrides),
  );
  const [editingAction, setEditingAction] = useState<CustomizableShortcutAction | null>(null);

  useEffect(() => {
    const onStorage = (event: StorageEvent) => {
      if (event.key !== SHORTCUT_OVERRIDES_STORAGE_KEY) return;
      setShortcutOverrides(readShortcutOverrides(initialOverrides));
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [initialOverrides]);

  const actions = useMemo(() => getCustomizableShortcutActions(), []);
  const updateOverrides = (next: ShortcutOverrides) => {
    setShortcutOverrides(next);
    writeShortcutOverrides(next);
    onOverridesChange?.(next);
  };
  const save = (actionId: ShortcutActionId, combo: ShortcutCombo, replaceActionId?: ShortcutActionId) => {
    const next = { ...shortcutOverrides, [actionId]: combo };
    if (replaceActionId) next[replaceActionId] = UNASSIGNED_SHORTCUT;
    updateOverrides(next);
  };
  const resetOne = (actionId: ShortcutActionId) => {
    const next = { ...shortcutOverrides };
    delete next[actionId];
    updateOverrides(next);
  };
  const resetAll = () => updateOverrides({});
  const displayFor = (action: CustomizableShortcutAction) => {
    const prefixStyle = "prefixStyle" in action && action.prefixStyle;
    const combo = prefixStyle
      ? getEffectiveShortcutPrefix(action.id, shortcutOverrides)
      : getEffectiveShortcutCombo(action.id, shortcutOverrides);
    return {
      formatted: formatShortcutForDisplay(combo),
      takesDigit: Boolean(prefixStyle && combo && combo !== UNASSIGNED_SHORTCUT),
    };
  };

  return { actions, shortcutOverrides, editingAction, setEditingAction, save, resetOne, resetAll, displayFor };
}
