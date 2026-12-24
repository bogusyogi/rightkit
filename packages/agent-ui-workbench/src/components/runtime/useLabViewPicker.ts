import { useState } from "react";

/** The picker entry that shows or hides the lab views instead of choosing a view. */
export const LAB_VIEWS_TOGGLE = "lab-views";

export function useLabViewPicker<T>(tabs: readonly T[], primaryTabs: readonly T[], activeTab: T) {
  const [showLabViews, setShowLabViews] = useState(false);
  const pickerTabs = tabs.filter(
    (tab) => showLabViews || primaryTabs.includes(tab) || tab === activeTab,
  );
  return {
    showLabViews,
    pickerTabs,
    toggleLabViews: () => setShowLabViews((shown) => !shown),
    choose: (value: string, onTab: (tab: T) => void) => {
      if (value === LAB_VIEWS_TOGGLE) setShowLabViews((shown) => !shown);
      else onTab(value as T);
    },
  } as const;
}
