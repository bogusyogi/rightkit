// The tab strip's rules: close-with-pointer width freezing, roving focus, the hover and Ctrl+Tab
// preview, drag-reorder, wheel and keyboard handling, and the per-tab menu state. No markup.
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type WheelEvent as ReactWheelEvent,
} from "react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { documentEvent } from "@rightkit/document-core/host";
import { scrollBehaviorForMotion } from "@rightkit/document-core/state/motion";
import { TAB_PIN_LIMIT, setTabPinned, useTabPins } from "./tabPinStore.js";
import type { TabStripProps } from "./tabStripProps.js";

/** Hover delay (ms) before the tab preview card appears. */
const HOVER_PREVIEW_DELAY = 600;
/** Gap (px) between a tab and its preview card, and the card's margin from the window edge. */
const PREVIEW_GAP = 6;
const PREVIEW_EDGE = 8;
const PREVIEW_WIDTH = 264;

type HoverPreview = { path: string; left: number; top: number };

/** Pointer distance (px) before a tab press becomes a drag-reorder. */
const DRAG_THRESHOLD = 4;

type PointerTabDrag = {
  element: HTMLElement;
  path: string;
  pointerId: number;
  startX: number;
  startY: number;
  moved: boolean;
};

type TabDropTarget = { toPath: string; position: "before" | "after" } | null;

export function useTabStripModel({
  docs,
  activePath,
  onActivate,
  onRequestClose,
  onCloseRight,
  onReorderTabs,
  onOverviewOpenChange,
  onClosePaths,
  onOpenBeside,
  besideSides,
  onCloseSplit,
}: TabStripProps) {
  const listRef = useRef<HTMLDivElement>(null);
  const pointerDrag = useRef<PointerTabDrag | null>(null);
  const suppressClickPath = useRef<string | null>(null);
  // Path of the tab that last held DOM focus — lets a removed focused tab hand focus
  // to its replacement instead of stranding focus on <body>.
  const lastFocusedTab = useRef<string | null>(null);
  const [focusPath, setFocusPath] = useState<string | null>(null);
  const [draggingPath, setDraggingPath] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<TabDropTarget>(null);
  const [docMenu, setDocMenu] = useState<{ doc: LoadedDocument; x: number; y: number } | null>(
    null,
  );
  // Pinned tabs (tabPinStore): the strip shows them first and narrow; the lifecycle keeps them first.
  const tabPins = useTabPins();
  const pinnedTabs = useMemo(() => new Set(tabPins), [tabPins]);
  // Tab preview: `hoverPreview` after the pointer rests on a tab; `cyclePath` while Ctrl+Tab is held.
  const [hoverPreview, setHoverPreview] = useState<HoverPreview | null>(null);
  const hoverTimer = useRef<number | undefined>(undefined);
  const [cyclePath, setCyclePath] = useState<string | null>(null);
  const [cycleAnchor, setCycleAnchor] = useState<{ left: number; top: number } | null>(null);
  // Chrome-style close: a pointer close freezes the surviving tabs at their widths so the
  // next × lands under the pointer; the widths relax when the pointer leaves the strip or
  // when the tabs change any other way (keyboard, menu, palette).
  const skipRelax = useRef(false);

  const freezeTabWidths = useCallback(() => {
    const list = listRef.current;
    if (!list) return;
    const tabs = [...list.querySelectorAll<HTMLElement>("[data-vr-tab]")];
    const widths = tabs.map((el) => el.getBoundingClientRect().width);
    const listWidth = list.getBoundingClientRect().width;
    tabs.forEach((el, i) => {
      el.style.flex = `0 0 ${widths[i]}px`;
    });
    list.style.flex = `0 0 ${listWidth}px`;
    list.dataset.vrFrozen = "";
  }, []);

  const relaxTabWidths = useCallback(() => {
    const list = listRef.current;
    if (!list || !("vrFrozen" in list.dataset)) return;
    delete list.dataset.vrFrozen;
    list.style.flex = "";
    for (const el of list.querySelectorAll<HTMLElement>("[data-vr-tab]")) el.style.flex = "";
    syncScrolledEdge(list);
  }, []);

  const closeWithPointer = useCallback(
    (path: string) => {
      freezeTabWidths();
      skipRelax.current = true;
      onRequestClose(path);
    },
    [freezeTabWidths, onRequestClose],
  );

  const onStripPointerLeave = useCallback(() => {
    skipRelax.current = false;
    relaxTabWidths();
  }, [relaxTabWidths]);

  const tabElFor = useCallback((path: string): HTMLElement | null => {
    const list = listRef.current;
    if (!list) return null;
    // dataset compare — paths can hold quotes/backslashes that defeat attribute selectors.
    for (const el of list.querySelectorAll<HTMLElement>("[data-vr-tab]")) {
      if (el.dataset.vrTabPath === path) return el;
    }
    return null;
  }, []);

  // Roving tabindex: the tabbable tab is the last-focused one while it's still open,
  // else the active tab, else the first — so the strip is always one Tab stop.
  const rovingPath =
    focusPath && docs.some((d) => d.path === focusPath)
      ? focusPath
      : activePath && docs.some((d) => d.path === activePath)
        ? activePath
        : docs[0]?.path;

  // The selected tab owns the roving slot whenever activation happened off-strip
  // (Ctrl+Tab, palette, jumpToTab) — Tab into the strip lands on the selected tab.
  useEffect(() => {
    const focusInStrip = !!listRef.current?.contains(document.activeElement);
    setFocusPath((current) =>
      focusInStrip && current && docs.some((d) => d.path === current) ? current : activePath,
    );
  }, [activePath, docs]);

  // Focused tab closed → move focus to the replacement (the new active tab, else the
  // first) — but only when focus was stranded on <body>, never stealing it back.
  useEffect(() => {
    const focused = lastFocusedTab.current;
    if (!focused) return;
    if (docs.some((d) => d.path === focused)) return;
    lastFocusedTab.current = null;
    if (document.activeElement && document.activeElement !== document.body) return;
    const replacement =
      activePath && docs.some((d) => d.path === activePath) ? activePath : docs[0]?.path;
    if (replacement) tabElFor(replacement)?.focus();
  }, [docs, activePath, tabElFor]);

  // ── Tab preview: hover after a short rest, and Ctrl+Tab held ─────────────────
  const previewAnchorFor = useCallback(
    (path: string): { left: number; top: number } | null => {
      const box = tabElFor(path)?.getBoundingClientRect();
      if (!box) return null;
      const maxLeft = window.innerWidth - PREVIEW_WIDTH - PREVIEW_EDGE;
      return {
        left: Math.max(PREVIEW_EDGE, Math.min(box.left, maxLeft)),
        top: box.bottom + PREVIEW_GAP,
      };
    },
    [tabElFor],
  );

  const cancelHoverPreview = useCallback(() => {
    window.clearTimeout(hoverTimer.current);
    hoverTimer.current = undefined;
    setHoverPreview(null);
  }, []);

  const onHoverStart = useCallback(
    (path: string) => {
      window.clearTimeout(hoverTimer.current);
      hoverTimer.current = window.setTimeout(() => {
        hoverTimer.current = undefined;
        const anchor = previewAnchorFor(path);
        if (anchor) setHoverPreview({ path, ...anchor });
      }, HOVER_PREVIEW_DELAY);
    },
    [previewAnchorFor],
  );

  useEffect(() => () => window.clearTimeout(hoverTimer.current), []);

  // Ctrl+Tab held: each Tab press moves the preview one tab along, as the switch itself does. The
  // Window-menu route (next-tab / prev-tab events) is covered too; a keydown just before such an event
  // is the same press, so it is counted once.
  useEffect(() => {
    let lastKeyTabAt = Number.NEGATIVE_INFINITY;
    const step = (dir: 1 | -1) => {
      if (docs.length < 2) return;
      setCyclePath((current) => {
        const base = current && docs.some((d) => d.path === current) ? current : activePath;
        const at = docs.findIndex((d) => d.path === base);
        const n = docs.length;
        return docs[((((at < 0 ? 0 : at) + dir) % n) + n) % n]?.path ?? current;
      });
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Tab" || !event.ctrlKey || event.altKey || event.metaKey) return;
      lastKeyTabAt = performance.now();
      step(event.shiftKey ? -1 : 1);
    };
    const onKeyUp = (event: KeyboardEvent) => {
      if (event.key === "Control") setCyclePath(null);
    };
    const onNextTab = () => {
      if (performance.now() - lastKeyTabAt > 150) step(1);
    };
    const onPrevTab = () => {
      if (performance.now() - lastKeyTabAt > 150) step(-1);
    };
    const clear = () => setCyclePath(null);
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", clear);
    window.addEventListener(documentEvent("next-tab"), onNextTab);
    window.addEventListener(documentEvent("prev-tab"), onPrevTab);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", clear);
      window.removeEventListener(documentEvent("next-tab"), onNextTab);
      window.removeEventListener(documentEvent("prev-tab"), onPrevTab);
    };
  }, [docs, activePath]);

  useLayoutEffect(() => {
    setCycleAnchor(cyclePath ? previewAnchorFor(cyclePath) : null);
  }, [cyclePath, previewAnchorFor]);

  // Any tab change that was not a pointer close (keyboard, menu, palette) relaxes at once.
  useEffect(() => {
    if (skipRelax.current) {
      skipRelax.current = false;
      return;
    }
    relaxTabWidths();
  }, [docs, relaxTabWidths]);

  // Keep the selected tab in view (activations via Ctrl+Tab / menu / palette too).
  // biome-ignore lint/correctness/useExhaustiveDependencies: docs is the trigger so a reordered active tab re-scrolls into view
  useEffect(() => {
    if (!activePath) return;
    const scroller = listRef.current;
    const reveal = () => revealTab(scroller, tabElFor(activePath));
    reveal();
    // Width changes (window resize, sidebar toggle, launch-time font/layout settle) can push
    // the active tab under the "+" without an activation — re-reveal on every resize.
    if (!scroller || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(reveal);
    observer.observe(scroller);
    return () => observer.disconnect();
  }, [activePath, docs, tabElFor]);

  // ── Pointer drag-reorder (pointer events, NOT HTML5 DnD) ──────────────────
  // Same state machine as the sidebar's vertical list, hit-testing horizontally:
  // the insertion point is the first sibling tab whose left half contains clientX —
  // "before" it — else "after" the last tab.
  const dropTargetAt = useCallback((clientX: number, fromPath: string): TabDropTarget => {
    const list = listRef.current;
    if (!list) return null;
    const els = [...list.querySelectorAll<HTMLElement>("[data-vr-tab]")]
      .map((el) => ({ path: el.dataset.vrTabPath, box: el.getBoundingClientRect() }))
      .filter((x): x is { path: string; box: DOMRect } => Boolean(x.path) && x.path !== fromPath);
    for (const { path, box } of els) {
      if (clientX < box.left + box.width / 2) {
        return { toPath: path, position: "before" };
      }
    }
    const last = els[els.length - 1];
    return last ? { toPath: last.path, position: "after" } : null;
  }, []);

  const beginPointerTabDrag = useCallback((path: string, event: ReactPointerEvent) => {
    if (event.button !== 0) return;
    if ((event.target as HTMLElement | null)?.closest?.("[data-vr-tab-action]")) return;
    const element = event.currentTarget as HTMLElement;
    try {
      element.setPointerCapture?.(event.pointerId);
    } catch {
      /* jsdom / synthetic pointers may lack capture */
    }
    pointerDrag.current = {
      element,
      path,
      pointerId: event.pointerId,
      startX: event.clientX,
      startY: event.clientY,
      moved: false,
    };
  }, []);

  const consumeSuppressedClick = useCallback((path: string, event: ReactMouseEvent) => {
    if (suppressClickPath.current !== path) return false;
    event.preventDefault();
    event.stopPropagation();
    suppressClickPath.current = null;
    return true;
  }, []);

  useEffect(() => {
    const onMove = (event: PointerEvent) => {
      const drag = pointerDrag.current;
      if (!drag || event.pointerId !== drag.pointerId) return;
      if (
        !drag.moved &&
        Math.hypot(event.clientX - drag.startX, event.clientY - drag.startY) <= DRAG_THRESHOLD
      ) {
        return;
      }
      if (!drag.moved) {
        drag.moved = true;
        setDraggingPath(drag.path);
        document.body.style.userSelect = "none";
      }
      const target = dropTargetAt(event.clientX, drag.path);
      setDropTarget((current) =>
        current?.toPath === target?.toPath && current?.position === target?.position
          ? current
          : target,
      );
      event.preventDefault();
    };
    const onUp = (event: PointerEvent) => {
      const drag = pointerDrag.current;
      pointerDrag.current = null;
      if (!drag) return;
      try {
        drag.element.releasePointerCapture?.(drag.pointerId);
      } catch {
        /* jsdom */
      }
      document.body.style.userSelect = "";
      setDropTarget(null);
      setDraggingPath(null);
      if (!drag.moved) return;
      event.preventDefault();
      // Only swallow the click when the drag lands on a REAL reorder target — a jitter
      // past the threshold with no target should still let the tab ACTIVATE (mirrors
      // Sidebar's fix for the "tab activation is laggy" report). The horizontal model
      // always resolves SOME before/after target, so a drop that leaves the tab where it
      // already sits (before its current right neighbor / after its current left one)
      // counts as a no-op too — no reorder call, no click suppression.
      const target = dropTargetAt(event.clientX, drag.path);
      if (target) {
        const fromIndex = docs.findIndex((d) => d.path === drag.path);
        const toIndex = docs.findIndex((d) => d.path === target.toPath);
        const isNoOp =
          (target.position === "before" && toIndex === fromIndex + 1) ||
          (target.position === "after" && toIndex === fromIndex - 1);
        if (!isNoOp) {
          suppressClickPath.current = drag.path;
          window.setTimeout(() => {
            if (suppressClickPath.current === drag.path) suppressClickPath.current = null;
          }, 0);
          onReorderTabs(drag.path, target.toPath, target.position);
        }
      }
    };
    const onCancel = (event: PointerEvent) => {
      const drag = pointerDrag.current;
      if (!drag || event.pointerId !== drag.pointerId) return;
      pointerDrag.current = null;
      try {
        drag.element.releasePointerCapture?.(drag.pointerId);
      } catch {
        /* jsdom */
      }
      document.body.style.userSelect = "";
      setDropTarget(null);
      setDraggingPath(null);
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      document.body.style.userSelect = "";
    };
  }, [docs, dropTargetAt, onReorderTabs]);

  // Vertical wheel/trackpad delta scrolls the strip horizontally (trackpads also send
  // deltaX — both fold into scrollLeft). No preventDefault: React's wheel listener is
  // passive and the header never scrolls vertically anyway.
  const onWheel = useCallback((event: ReactWheelEvent<HTMLDivElement>) => {
    const el = listRef.current;
    if (!el) return;
    const unit = event.deltaMode === 1 ? 16 : 1; // DOM_DELTA_LINE → ~16px per line
    const delta = (event.deltaY + event.deltaX) * unit;
    if (delta) el.scrollLeft += delta;
  }, []);

  // A preview anchored to a tab that scrolls away is dropped rather than left floating.
  const onScroll = useCallback(() => {
    syncScrolledEdge(listRef.current);
    cancelHoverPreview();
  }, [cancelHoverPreview]);

  // ── Keyboard: roving tabindex + automatic activation (ARIA tabs pattern) ──
  const onListKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      const tabEl = (event.target as HTMLElement | null)?.closest?.(
        "[data-vr-tab]",
      ) as HTMLElement | null;
      if (!tabEl) return;
      const path = tabEl.dataset.vrTabPath;
      if (!path) return;
      const index = docs.findIndex((d) => d.path === path);
      if (index < 0) return;
      let nextIndex: number | null = null;
      switch (event.key) {
        case "ArrowRight":
          nextIndex = (index + 1) % docs.length;
          break;
        case "ArrowLeft":
          nextIndex = (index - 1 + docs.length) % docs.length;
          break;
        case "Home":
          nextIndex = 0;
          break;
        case "End":
          nextIndex = docs.length - 1;
          break;
        case "Delete":
        case "Backspace":
          event.preventDefault();
          onRequestClose(path);
          return;
        case "Enter":
        case " ":
          // A real <button> inside the tab (the ×) handles its own Enter/Space — don't
          // double-fire activate + close for the same keypress.
          if ((event.target as HTMLElement).tagName === "BUTTON") return;
          event.preventDefault();
          onActivate(path);
          return;
        default:
          return;
      }
      event.preventDefault();
      const next = docs[nextIndex];
      if (!next) return;
      // Automatic activation: focus moves and the tab is selected in the same step.
      tabElFor(next.path)?.focus();
      onActivate(next.path);
    },
    [docs, onActivate, onRequestClose, tabElFor],
  );

  const onTabFocused = useCallback((path: string) => {
    lastFocusedTab.current = path;
    setFocusPath(path);
  }, []);

  const onTabBlurred = useCallback((relatedTarget: EventTarget | null) => {
    const node = relatedTarget as Node | null;
    if (!node) return; // focus went nowhere/nowhere visible — the docs-change effect decides
    if (listRef.current?.contains(node)) return; // moved to a sibling tab / the × inside it
    lastFocusedTab.current = null;
  }, []);

  const openDocMenu = useCallback(
    (doc: LoadedDocument, event: ReactMouseEvent) => {
      event.preventDefault();
      onOverviewOpenChange(false);
      cancelHoverPreview();
      setDocMenu({ doc, x: event.clientX, y: event.clientY });
    },
    [onOverviewOpenChange, cancelHoverPreview],
  );

  // Close other tabs keeps pinned tabs: only unpinned tabs other than `path` go.
  const closeOthersOf = useCallback(
    (path: string) => {
      onClosePaths(docs.filter((d) => d.path !== path && !pinnedTabs.has(d.path)).map((d) => d.path));
    },
    [docs, onClosePaths, pinnedTabs],
  );

  const toggleTabPin = useCallback(
    (path: string) => {
      setTabPinned(path, !pinnedTabs.has(path));
    },
    [pinnedTabs],
  );

  // Bound to the menu's doc so the same menu instance works for any tab.
  const closeMenuRight = useCallback(() => {
    if (docMenu) onCloseRight(docMenu.doc.path);
  }, [docMenu, onCloseRight]);

  const scrollTabs = useCallback((direction: -1 | 1) => scrollStrip(listRef.current, direction), []);
  const closeDocMenu = useCallback(() => setDocMenu(null), []);

  const previewPath = cyclePath ?? hoverPreview?.path ?? null;
  const previewDoc =
    previewPath && !docMenu ? docs.find((d) => d.path === previewPath) : undefined;
  const previewPos = cyclePath ? cycleAnchor : hoverPreview;

  // The split rows of the open tab menu: offered only where they apply to that tab.
  const menuOpenBeside =
    docMenu &&
    onOpenBeside &&
    docs.length > 1 &&
    docMenu.doc.path !== activePath &&
    !besideSides?.includes(docMenu.doc.path)
      ? onOpenBeside
      : undefined;
  const menuCloseSplit =
    docMenu && onCloseSplit && besideSides?.includes(docMenu.doc.path) ? onCloseSplit : undefined;

  return {
    listRef,
    rovingPath,
    draggingPath,
    dropTarget,
    docMenu,
    closeDocMenu,
    pinnedTabs,
    pinLimitReached: tabPins.length >= TAB_PIN_LIMIT,
    menuOpenBeside,
    menuCloseSplit,
    previewDoc,
    previewPos,
    closeWithPointer,
    onStripPointerLeave,
    beginPointerTabDrag,
    consumeSuppressedClick,
    onWheel,
    onScroll,
    onListKeyDown,
    onTabFocused,
    onTabBlurred,
    onHoverStart,
    cancelHoverPreview,
    openDocMenu,
    closeOthersOf,
    toggleTabPin,
    closeMenuRight,
    scrollTabs,
  };
}

/** A press on a tab: presses on its own action button and the click that ends a drag do not activate. */
export function tabClick(
  event: ReactMouseEvent,
  path: string,
  consumeSuppressedClick: (path: string, event: ReactMouseEvent) => boolean,
  onActivate: (path: string) => void,
) {
  if ((event.target as HTMLElement | null)?.closest?.("[data-vr-tab-action]")) {
    return;
  }
  if (consumeSuppressedClick(path, event)) return;
  onActivate(path);
}

/** Middle-click closes an unpinned tab, anywhere on it including over the ×. A pinned tab
 *  stays open: it is closed from its menu or the keyboard. */
export function tabAuxClick(
  event: ReactMouseEvent,
  path: string,
  pinned: boolean,
  onPointerClose: (path: string) => void,
) {
  if (event.button !== 1) return;
  event.preventDefault();
  if (pinned) return;
  onPointerClose(path);
}

/** Marks which ends of the scroller have tabs hidden past them, so CSS fades those edges
 *  instead of slicing a tab. Set directly on the element: scrolling must not re-render. */
function syncScrolledEdge(el: HTMLElement | null) {
  if (!el) return;
  if (el.scrollLeft > 2) el.dataset.vrScrolled = "";
  else delete el.dataset.vrScrolled;
  if (el.scrollLeft + el.clientWidth < el.scrollWidth - 2) el.dataset.vrMoreEnd = "";
  else delete el.dataset.vrMoreEnd;
}

/** Scroll only the strip (never ancestors, unlike scrollIntoView) so `tab` sits clear of
 *  both edge fades. */
const REVEAL_PAD_START = 28;
const REVEAL_PAD_END = 28;
function revealTab(scroller: HTMLElement | null, tab: HTMLElement | null | undefined) {
  if (!scroller || !tab) return;
  const s = scroller.getBoundingClientRect();
  const t = tab.getBoundingClientRect();
  if (t.left < s.left + REVEAL_PAD_START) scroller.scrollLeft -= s.left + REVEAL_PAD_START - t.left;
  else if (t.right > s.right - REVEAL_PAD_END)
    scroller.scrollLeft += t.right - (s.right - REVEAL_PAD_END);
  syncScrolledEdge(scroller);
}

/** Page the strip by most of its visible width (the ‹ › buttons shown while tabs overflow). */
function scrollStrip(el: HTMLElement | null, direction: -1 | 1) {
  if (!el) return;
  el.scrollBy({
    left: direction * Math.max(120, el.clientWidth * 0.7),
    behavior: scrollBehaviorForMotion(),
  });
}
