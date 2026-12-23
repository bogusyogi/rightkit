import { useCallback, useEffect, useState } from "react";
import { usePersistedState } from "@rightkit/react-shell/react";
import { usePaletteStore } from "@rightkit/agent-ui-core/state/paletteStore";

/** Sidebar collapsed state, stored as "1" / "0" under the host's key. */
export function useSidebarCollapsed(storageKey: string) {
  const [sidebarCollapsed, setSidebarCollapsed] = usePersistedState<boolean>(storageKey, false, {
    parse: (raw) => raw === "1",
    serialize: (value) => (value ? "1" : "0"),
  });
  const toggleSidebar = useCallback(
    () => setSidebarCollapsed((collapsed) => !collapsed),
    [setSidebarCollapsed],
  );
  return { sidebarCollapsed, toggleSidebar };
}

/** True from the first time `open` is true, so a lazy surface loads once and stays mounted. */
export function useLoadedOnce(open: boolean) {
  const [loaded, setLoaded] = useState(false);
  useEffect(() => {
    if (open) setLoaded(true);
  }, [open]);
  return loaded;
}

export function toggleCommandPalette() {
  const palette = usePaletteStore.getState();
  if (palette.isOpen) palette.close();
  else palette.open("global");
}
