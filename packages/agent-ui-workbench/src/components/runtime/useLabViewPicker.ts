import { useState } from "react";

export function useLabViewPicker<T>(tabs: readonly T[], primaryTabs: readonly T[], activeTab: T) {
  const [showLabViews, setShowLabViews] = useState(false);
  const pickerTabs = tabs.filter(
    (tab) => showLabViews || primaryTabs.includes(tab) || tab === activeTab,
  );
  return {
    showLabViews,
    pickerTabs,
    toggleLabViews: () => setShowLabViews((shown) => !shown),
  } as const;
}
