// Keyboard behaviour for a horizontal `role="tablist"` the host draws itself: roving tab stop, Left/Right
// with wrap, Home/End, selection following focus. Imports only `react`.
import { useRef, type KeyboardEvent } from "react";
import { navNeighborIndex } from "./nav.js";

export function useTabList<E extends HTMLElement = HTMLDivElement>() {
  const listRef = useRef<E>(null);

  /** `onKeyDown` of the tab at `index`: focuses the target tab and clicks it. */
  function onTabKeyDown(event: KeyboardEvent<HTMLElement>, index: number): void {
    const tabs = listRef.current?.querySelectorAll<HTMLElement>('[role="tab"]');
    const next = navNeighborIndex("horizontal", event.key, index, tabs?.length ?? 0);
    if (next === null || !tabs) return;
    event.preventDefault();
    tabs[next].focus();
    tabs[next].click();
  }

  /** The tab stop: the active tab, or the first when none is active. */
  const tabIndexFor = (id: string, activeId: string, index: number): 0 | -1 =>
    id === activeId || (!activeId && index === 0) ? 0 : -1;

  return { listRef, onTabKeyDown, tabIndexFor };
}
