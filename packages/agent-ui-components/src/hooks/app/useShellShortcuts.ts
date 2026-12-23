import { useEffect } from "react";
import {
  cancelPendingShortcut,
  registerShortcut,
  rightKitShortcuts,
  syncShortcutBindings,
} from "@rightkit/agent-ui-core/lib/shortcuts/dispatcher";

export interface ShortcutOverrideSource {
  read: () => Parameters<typeof syncShortcutBindings>[0];
  /** Window event the host fires after it saves overrides. */
  changedEvent: string;
  storageKey: string;
}

/**
 * Register the shell's shortcuts while mounted and keep user overrides applied. Pass a memoised list:
 * a new list registers everything again.
 */
export function useShellShortcuts(
  shortcuts: ReadonlyArray<Parameters<typeof registerShortcut>[0]>,
  { read, changedEvent, storageKey }: ShortcutOverrideSource,
) {
  useEffect(() => {
    const unregister = shortcuts.map((shortcut) => registerShortcut(shortcut));
    // The registry owns the keydown listener; repeats are decided per binding (see `registerShortcut`).
    const detach = rightKitShortcuts.attach();
    const syncOverrides = () => syncShortcutBindings(read());
    syncOverrides();
    const onStorage = (event: StorageEvent) => {
      if (event.key === null || event.key === storageKey) syncOverrides();
    };
    const onBlur = () => cancelPendingShortcut();
    window.addEventListener(changedEvent, syncOverrides);
    window.addEventListener("storage", onStorage);
    window.addEventListener("blur", onBlur);
    return () => {
      detach();
      window.removeEventListener(changedEvent, syncOverrides);
      window.removeEventListener("storage", onStorage);
      window.removeEventListener("blur", onBlur);
      cancelPendingShortcut();
      unregister.forEach((remove) => {
        remove();
      });
    };
  }, [shortcuts, read, changedEvent, storageKey]);
}
