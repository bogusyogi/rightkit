import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type ReactNode,
} from "react";
import { platformCapabilities, type Platform, type WindowControlLabels } from "@rightkit/platform-ui";
import { usePlatform } from "@rightkit/platform-ui/react";
import { CaptionControls, type CaptionButtons, type CaptionGlyphs } from "./layout.js";
import type { CaptionAdapter } from "../bridge.js";
import { useShellOptional } from "./provider.js";
import type { TabItem } from "./tabs.js";
import type { SlotClasses } from "./slots.js";
import { cx } from "./ui.js";

/*
 * The fused title bar: the signature layout of the Right suite. The sidebar header carries the app's identity, the page
 * (or the selected tab) is a sheet that grows out of the body into the title bar through two concave corners, and the
 * selected sidebar row (`.rk-item.is-active`, drawn by NavList) flows into the same surface. Colour, icons and accent
 * stay the app's own (`--rk-accent`, `--rk-brand`); the connected silhouette is the shared part.
 * Prior art: ViewRight's TabStrip / TabFuseCurves (rightkit#1060).
 */

const CURVE_PATH = "M12 0V12H0A12 12 0 0 0 12 0Z";

/**
 * The two concave corners that join a sheet to the surface below it. Put them inside a `position: relative` element
 * whose bottom edge sits on the body. Positioning is inline (works without shell.css); `fill` overrides
 * `--rk-fuse-fill` / `--rk-plane`.
 */
export function FusedCurves({ fill, size = 12 }: { fill?: string; size?: number } = {}) {
  return (
    <>
      {(["left", "right"] as const).map((side) => (
        <svg
          key={side}
          className={`rk-fused__curve rk-fused__curve--${side}`}
          data-rk-fuse-curve={side}
          aria-hidden="true"
          focusable="false"
          width={size}
          height={size}
          viewBox="0 0 12 12"
          style={{ position: "absolute", bottom: 0, [side]: -size, width: size, height: size, pointerEvents: "none", ...(side === "right" ? { transform: "scaleX(-1)" } : {}), ...(fill ? { fill } : {}) }}
        >
          <path d={CURVE_PATH} />
        </svg>
      ))}
    </>
  );
}

interface FusedContext {
  /** Actions drawn inside the page sheet (`actionsPlacement="sheet"`), else null. */
  sheetActions: ReactNode;
}
const FusedCtx = createContext<FusedContext>({ sheetActions: null });

export interface FusedTitlebarProps {
  /** Sidebar header: the app's identity (logo, name, workspace switcher). It sits over the sidebar column. */
  header?: ReactNode;
  /** Width of the header column. Default: the sidebar width (`--rk-sidebar-width`); pass `"auto"` with a collapsed sidebar. */
  headerWidth?: number | string;
  /** The fused element: a {@link PageTab} (one page) or {@link FusedTabs} (several). */
  children?: ReactNode;
  /** Contextual actions for the page, on the right. Buttons and inputs here keep their own behaviour; the gaps still drag the window. */
  actions?: ReactNode;
  /**
   * Where `actions` go. `"bar"` (default, the Pulse mockup): on the chrome band right of the sheet. `"sheet"`: inside
   * the page sheet, which then spans the bar (page title left, actions right, one surface). `"sheet"` applies to
   * `PageTab` only; `FusedTabs` always leaves actions on the bar.
   */
  actionsPlacement?: "bar" | "sheet";
  /**
   * The sheet meets the body's top-left corner (the sidebar edge): the body's corner is squared and the first sheet
   * has no left curve. Default true. Pass false when the sidebar is collapsed and the body keeps its rounded corner.
   */
  flush?: boolean;
  /** Window controls for Windows/Linux. Without them, room for three caption buttons is still reserved when the platform draws its own. */
  windowControls?: CaptionAdapter;
  windowControlLabels?: WindowControlLabels;
  captionGlyphs?: CaptionGlyphs;
  maximized?: boolean;
  captionButtons?: CaptionButtons;
  platform?: Platform;
  className?: string;
  /** Extra classes per region. */
  slots?: SlotClasses<"root" | "head" | "identity" | "lights" | "main" | "drag" | "actions" | "caption">;
}

/**
 * The fused title bar. Pass it to `AppShell`'s `titlebar` prop, or place it above `rk-body` in a custom layout. The
 * whole bar is a native drag region (`data-tauri-drag-region` on every non-interactive element, which is what Tauri
 * needs), so the window drags from the header, the page title, the gaps between tabs and the free space. Tabs and
 * actions are the only things that do not drag. macOS reserves the traffic lights (overlay title bar); Windows draws
 * the caption buttons or reserves their room.
 */
export function FusedTitlebar({ header, headerWidth, children, actions, actionsPlacement = "bar", flush = true, windowControls, windowControlLabels, captionGlyphs, maximized, captionButtons, platform: platformProp, className, slots }: FusedTitlebarProps) {
  const detected = usePlatform();
  const provided = useShellOptional()?.platform;
  const platform = platformProp ?? provided ?? detected;
  const caps = platformCapabilities(platform);
  const drawCaption = caps.customCaptionButtons && windowControls;
  const reserveCaption = caps.customCaptionButtons && !windowControls;
  const inSheet = actionsPlacement === "sheet";
  const actionsNode = actions ? (
    <div className={cx("rk-fused__actions", slots?.actions)} data-tauri-drag-region>
      {actions}
    </div>
  ) : null;
  const style = headerWidth !== undefined ? ({ width: headerWidth } as CSSProperties) : undefined;
  return (
    <header className={cx("rk-fused", reserveCaption && "rk-fused--reserve-caption", className, slots?.root)} data-rk-fused data-rk-flush={flush || undefined} data-tauri-drag-region>
      <div className={cx("rk-fused__head", slots?.head)} style={style} data-tauri-drag-region>
        {caps.nativeTrafficLights ? <span className={cx("rk-fused__lights", slots?.lights)} data-tauri-drag-region /> : null}
        {header ? (
          <div className={cx("rk-fused__identity", slots?.identity)} data-tauri-drag-region>
            {header}
          </div>
        ) : null}
      </div>
      <div className={cx("rk-fused__main", slots?.main)} data-tauri-drag-region>
        <FusedCtx.Provider value={{ sheetActions: inSheet ? actionsNode : null }}>{children}</FusedCtx.Provider>
        <div className={cx("rk-fused__drag", slots?.drag)} data-tauri-drag-region />
        {inSheet ? null : actionsNode}
      </div>
      {drawCaption ? <CaptionControls adapter={windowControls} labels={windowControlLabels} className={slots?.caption} glyphs={captionGlyphs} maximized={maximized} buttons={captionButtons} /> : null}
    </header>
  );
}

export interface PageTabProps {
  /** The page title. Sentence case, one line. */
  children: ReactNode;
  /** Leading icon or status dot. Tinted with the app's accent (`--rk-accent`). */
  icon?: ReactNode;
  /** Trailing slot inside the sheet, after the title (a count, a status pill). */
  trailing?: ReactNode;
  /** Heading level, 1 to 6. Default 1: the title is the page's heading, so the body should not repeat an `h1`. */
  level?: 1 | 2 | 3 | 4 | 5 | 6;
  /** `id` of the heading, for the body's `aria-labelledby`. */
  id?: string;
  className?: string;
}

/**
 * One page title, fused into the body. It is a heading, not a tab: no tab role, no close button, no focus stop, not
 * reorderable, and the window drags from it, so it never looks or behaves like a browser tab.
 */
export function PageTab({ children, icon, trailing, level = 1, id, className }: PageTabProps) {
  const { sheetActions } = useContext(FusedCtx);
  const Heading = `h${level}` as "h1";
  return (
    <div className={cx("rk-fused__sheet rk-fused__page", sheetActions ? "rk-fused__sheet--wide" : false, className)} data-rk-fused-page data-tauri-drag-region>
      <FusedCurves />
      {icon ? (
        <span className="rk-fused__icon" aria-hidden="true" data-tauri-drag-region>
          {icon}
        </span>
      ) : null}
      <Heading id={id} className="rk-fused__title" data-tauri-drag-region>
        {children}
      </Heading>
      {trailing}
      {sheetActions}
    </div>
  );
}

export interface FusedTabsProps {
  tabs: readonly TabItem[];
  /** Id of the selected tab, or null for none. */
  activeId: string | null;
  onSelect: (id: string) => void;
  /** Close a tab (button, middle click, Delete). Without it no tab is closable; the owner confirms unsaved work. */
  onClose?: (id: string) => void;
  /** Move tab `id` to index `toIndex` of the order without it (pointer drag, Alt+Shift+Arrow). Without it tabs do not reorder. */
  onReorder?: (id: string, toIndex: number) => void;
  /** Accessible name of the tablist. */
  label: string;
  /** Arrow keys select as they move (`"automatic"`, default) or only move focus (`"manual"`). */
  activation?: "automatic" | "manual";
  /** Slot before the tabs (a tab overview button). */
  leading?: ReactNode;
  /** Slot after the tabs (a new-tab button). It stays visible while the tabs scroll. */
  trailing?: ReactNode;
  /** Right-click on a tab, for the owner's menu. The default menu is suppressed only when this is given. */
  onTabContextMenu?: (id: string, event: ReactMouseEvent) => void;
  /** `id` of each tab button. Default: generated from the strip's id and the tab id. */
  tabId?: (tab: TabItem) => string;
  /** Extra `data-*` attributes per tab button. Keys not starting with `data-` are ignored. */
  tabButtonData?: (tab: TabItem, state: { active: boolean }) => Readonly<Record<string, string | undefined>> | undefined;
  /** Replaces the icon, label and dirty marker of a tab; the tab button, close button and roles stay. */
  renderTabContent?: (tab: TabItem, state: { active: boolean }) => ReactNode;
  scrollLeftLabel?: string;
  scrollRightLabel?: string;
  /** Close button name from the tab title. Default `Close <title>`. */
  closeLabel?: (title: string) => string;
  /** Name of the unsaved marker. Default `Unsaved changes`. */
  dirtyLabel?: string;
  className?: string;
}

const DRAG_THRESHOLD = 4;
const REVEAL_PAD = 28;
const textOf = (tab: TabItem) => tab.title ?? (typeof tab.label === "string" ? tab.label : tab.id);
const data = (...sources: (Readonly<Record<string, string | undefined>> | undefined)[]) => {
  const out: Record<string, string> = {};
  for (const source of sources) if (source) for (const [k, v] of Object.entries(source)) if (k.startsWith("data-") && v !== undefined) out[k] = v;
  return out;
};
const reducedMotion = () => typeof window !== "undefined" && typeof window.matchMedia === "function" && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

interface PointerDrag {
  id: string;
  pointerId: number;
  startX: number;
  startY: number;
  moved: boolean;
}

/**
 * The multi-tab form: the selected tab is the sheet, fused into the body; the others sit on the chrome band. `tablist`
 * and `tab` roles with a roving tabindex (Left/Right/Home/End, Delete closes, Alt+Shift+Arrow reorders), pointer drag
 * reorder (pointer events, so it also works where the window's native file-drop handling disables HTML5 drag and
 * drop), middle-click close, an unsaved marker, and overflow scrolling with edge fades. Controlled and
 * document-agnostic: the owner holds the tabs, the selection and the order. The tabpanel stays the owner's
 * (`TabItem.panelId`). Reduced motion is honoured: no transitions, instant scrolling.
 */
export function FusedTabs({ tabs, activeId, onSelect, onClose, onReorder, label, activation = "automatic", leading, trailing, onTabContextMenu, tabId, tabButtonData, renderTabContent, scrollLeftLabel = "Scroll tabs left", scrollRightLabel = "Scroll tabs right", closeLabel = (title) => `Close ${title}`, dirtyLabel = "Unsaved changes", className }: FusedTabsProps) {
  const baseId = useId();
  const scrollerRef = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ start: false, end: false });
  const [focusId, setFocusId] = useState<string | null>(null);
  const [dragId, setDragId] = useState<string | null>(null);
  const [drop, setDrop] = useState<{ id: string; after: boolean } | null>(null);
  const dragRef = useRef<PointerDrag | null>(null);
  const suppressClick = useRef<string | null>(null);
  // The pointer listeners are attached once; they read the latest props from here.
  const live = useRef({ tabs, onReorder });
  live.current = { tabs, onReorder };

  const enabledIds = tabs.filter((t) => !t.disabled).map((t) => t.id);
  const fallback = activeId !== null && enabledIds.includes(activeId) ? activeId : (enabledIds[0] ?? null);
  const roving = focusId !== null && enabledIds.includes(focusId) ? focusId : fallback;
  const closable = (tab: TabItem) => Boolean(onClose) && tab.closable !== false;

  const tabEl = useCallback((id: string) => scrollerRef.current?.querySelector<HTMLElement>(`[data-rk-fused-tab-button="${CSS.escape(id)}"]`) ?? null, []);

  const measure = useCallback(() => {
    const el = scrollerRef.current;
    if (!el) return;
    const start = el.scrollLeft > 2;
    const end = el.scrollLeft + el.clientWidth < el.scrollWidth - 2;
    setEdges((prev) => (prev.start === start && prev.end === end ? prev : { start, end }));
  }, []);

  // Keep the selected tab clear of both edge fades; scroll only the strip, never an ancestor.
  // biome-ignore lint/correctness/useExhaustiveDependencies: `tabs` is the trigger, so a reordered active tab re-scrolls into view
  useEffect(() => {
    const scroller = scrollerRef.current;
    if (!scroller) return;
    const reveal = () => {
      const active = activeId === null ? null : scroller.querySelector<HTMLElement>(`[data-rk-fused-tab="${CSS.escape(activeId)}"]`);
      if (active) {
        const s = scroller.getBoundingClientRect();
        const t = active.getBoundingClientRect();
        if (t.left < s.left + REVEAL_PAD) scroller.scrollLeft -= s.left + REVEAL_PAD - t.left;
        else if (t.right > s.right - REVEAL_PAD) scroller.scrollLeft += t.right - (s.right - REVEAL_PAD);
      }
      measure();
    };
    reveal();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(reveal);
    observer.observe(scroller);
    return () => observer.disconnect();
  }, [activeId, tabs, measure]);

  // Pointer drag reorder: the insertion point is the first other tab whose left half holds the pointer, else after the last.
  useEffect(() => {
    const targetAt = (x: number, from: string) => {
      const others = [...(scrollerRef.current?.querySelectorAll<HTMLElement>("[data-rk-fused-tab]") ?? [])].filter((el) => el.dataset.rkFusedTab !== from);
      for (const el of others) {
        const box = el.getBoundingClientRect();
        if (x < box.left + box.width / 2) return { id: el.dataset.rkFusedTab as string, after: false };
      }
      const last = others[others.length - 1];
      return last ? { id: last.dataset.rkFusedTab as string, after: true } : null;
    };
    const finish = () => {
      const d = dragRef.current;
      dragRef.current = null;
      document.body.style.userSelect = "";
      setDrop(null);
      setDragId(null);
      return d;
    };
    const onMove = (e: PointerEvent) => {
      const d = dragRef.current;
      if (!d || e.pointerId !== d.pointerId) return;
      // The release happened outside the window: end the drag instead of leaving it stuck.
      if (e.buttons === 0) {
        finish();
        return;
      }
      if (!d.moved && Math.hypot(e.clientX - d.startX, e.clientY - d.startY) <= DRAG_THRESHOLD) return;
      if (!d.moved) {
        d.moved = true;
        setDragId(d.id);
        document.body.style.userSelect = "none";
      }
      const t = targetAt(e.clientX, d.id);
      setDrop((prev) => (prev?.id === t?.id && prev?.after === t?.after ? prev : t));
      e.preventDefault();
    };
    const onUp = (e: PointerEvent) => {
      const d = dragRef.current;
      if (!d || e.pointerId !== d.pointerId) return;
      const target = d.moved ? targetAt(e.clientX, d.id) : null;
      finish();
      if (!d.moved || !target) return;
      const { tabs: order, onReorder: reorder } = live.current;
      const rest = order.filter((t) => t.id !== d.id);
      const at = rest.findIndex((t) => t.id === target.id);
      const from = order.findIndex((t) => t.id === d.id);
      const to = at < 0 ? -1 : target.after ? at + 1 : at;
      // A drop that leaves the tab where it is is a no-op, so the click still selects it.
      if (to < 0 || to === from || !reorder) return;
      suppressClick.current = d.id;
      window.setTimeout(() => {
        if (suppressClick.current === d.id) suppressClick.current = null;
      }, 0);
      reorder(d.id, to);
    };
    const onCancel = (e: PointerEvent) => {
      if (dragRef.current && e.pointerId === dragRef.current.pointerId) finish();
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
  }, []);

  const onKeyDown = (event: ReactKeyboardEvent<HTMLButtonElement>, tab: TabItem) => {
    if (event.nativeEvent.isComposing) return;
    const at = enabledIds.indexOf(tab.id);
    const order = tabs.findIndex((t) => t.id === tab.id);
    if (event.altKey && event.shiftKey && onReorder && (event.key === "ArrowLeft" || event.key === "ArrowRight")) {
      event.preventDefault();
      const to = event.key === "ArrowLeft" ? order - 1 : order + 1;
      if (to >= 0 && to < tabs.length) {
        onReorder(tab.id, to);
        requestAnimationFrame(() => tabEl(tab.id)?.focus());
      }
      return;
    }
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    let next: string | undefined;
    if (event.key === "ArrowRight") next = enabledIds[(at + 1) % enabledIds.length];
    else if (event.key === "ArrowLeft") next = enabledIds[(at - 1 + enabledIds.length) % enabledIds.length];
    else if (event.key === "Home") next = enabledIds[0];
    else if (event.key === "End") next = enabledIds[enabledIds.length - 1];
    else if (event.key === "Delete" && closable(tab)) {
      event.preventDefault();
      const neighbour = enabledIds[at + 1] ?? enabledIds[at - 1];
      onClose?.(tab.id);
      if (neighbour) requestAnimationFrame(() => tabEl(neighbour)?.focus());
      return;
    } else return;
    event.preventDefault();
    if (next === undefined) return;
    tabEl(next)?.focus();
    if (activation === "automatic") onSelect(next);
  };

  const scrollBy = (dir: -1 | 1) => {
    const el = scrollerRef.current;
    if (el) el.scrollBy({ left: dir * Math.max(120, el.clientWidth * 0.7), behavior: reducedMotion() ? "auto" : "smooth" });
  };

  const beginDrag = (tab: TabItem, event: ReactPointerEvent<HTMLElement>) => {
    if (!onReorder || tab.disabled || event.button !== 0 || (event.target as HTMLElement).closest("[data-rk-fused-close]")) return;
    const id = tab.id;
    // No pointer capture: it would retarget the click away from the tab button. Window listeners follow the drag.
    dragRef.current = { id, pointerId: event.pointerId, startX: event.clientX, startY: event.clientY, moved: false };
  };

  const arrow = (dir: -1 | 1, text: string) => (
    <button type="button" tabIndex={-1} aria-label={text} title={text} className={cx("rk-fused__arrow", dir < 0 ? "rk-fused__arrow--start" : "rk-fused__arrow--end")} onClick={() => scrollBy(dir)}>
      <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true" focusable="false">
        <path d={dir < 0 ? "M10 3 5 8l5 5" : "m6 3 5 5-5 5"} fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" />
      </svg>
    </button>
  );

  return (
    <div className={cx("rk-fused__tabs", className)}>
      {leading ? <div className="rk-fused__leading">{leading}</div> : null}
      {edges.start ? arrow(-1, scrollLeftLabel) : null}
      <div
        ref={scrollerRef}
        className="rk-fused__scroller"
        data-tauri-drag-region
        data-rk-scrolled={edges.start || undefined}
        data-rk-more={edges.end || undefined}
        onScroll={measure}
        onWheel={(e) => {
          // Vertical wheel and trackpad deltas scroll the strip sideways.
          const el = scrollerRef.current;
          const delta = (e.deltaY + e.deltaX) * (e.deltaMode === 1 ? 16 : 1);
          if (el && delta) el.scrollLeft += delta;
        }}
        onBlur={(e) => {
          if (!scrollerRef.current?.contains(e.relatedTarget as Node | null)) setFocusId(null);
        }}
      >
        <div role="tablist" aria-label={label} aria-orientation="horizontal" className="rk-fused__list" data-tauri-drag-region>
          {tabs.map((tab) => {
            const active = tab.id === activeId;
            const title = textOf(tab);
            const dropping = drop?.id === tab.id && dragId !== tab.id;
            return (
              <div
                key={tab.id}
                role="presentation"
                data-rk-fused-tab={tab.id}
                className={cx("rk-fused__tab", active && "is-active", tab.dirty && "is-dirty", tab.disabled && "is-disabled", dragId === tab.id && "is-dragging", dropping && (drop?.after ? "is-drop-after" : "is-drop-before"), tab.className)}
                onPointerDown={(e) => beginDrag(tab, e)}
                onClickCapture={(e) => {
                  if (suppressClick.current === tab.id) {
                    e.preventDefault();
                    e.stopPropagation();
                    suppressClick.current = null;
                  }
                }}
                onAuxClick={(e) => {
                  if (e.button === 1 && closable(tab)) {
                    e.preventDefault();
                    onClose?.(tab.id);
                  }
                }}
                onMouseDown={(e) => {
                  if (e.button === 1 && closable(tab)) e.preventDefault();
                }}
                onContextMenu={(e) => {
                  if (!onTabContextMenu) return;
                  e.preventDefault();
                  onTabContextMenu(tab.id, e);
                }}
              >
                {active ? <FusedCurves /> : null}
                <button
                  type="button"
                  role="tab"
                  {...data(tab.dataAttributes, tabButtonData?.(tab, { active }))}
                  id={tabId ? tabId(tab) : `${baseId}-tab-${tab.id}`}
                  data-rk-fused-tab-button={tab.id}
                  aria-selected={active}
                  aria-controls={tab.panelId}
                  disabled={tab.disabled}
                  tabIndex={tab.id === roving ? 0 : -1}
                  title={title}
                  className={cx("rk-fused__tab-button", tab.buttonClassName)}
                  onClick={() => onSelect(tab.id)}
                  onFocus={() => setFocusId(tab.id)}
                  onKeyDown={(e) => onKeyDown(e, tab)}
                >
                  {renderTabContent ? (
                    renderTabContent(tab, { active })
                  ) : (
                    <>
                      {tab.icon ? (
                        <span className="rk-fused__icon" aria-hidden="true">
                          {tab.icon}
                        </span>
                      ) : null}
                      <span className="rk-fused__label">{tab.label}</span>
                      {tab.dirty ? <span className="rk-fused__dirty" role="img" aria-label={dirtyLabel} /> : null}
                    </>
                  )}
                </button>
                {tab.trailing}
                {closable(tab) ? (
                  <button type="button" tabIndex={-1} data-rk-fused-close aria-label={closeLabel(title)} title="Close" className="rk-fused__close" onClick={() => onClose?.(tab.id)}>
                    <svg viewBox="0 0 16 16" width="12" height="12" aria-hidden="true" focusable="false">
                      <path d="m4 4 8 8M12 4l-8 8" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
                    </svg>
                  </button>
                ) : null}
              </div>
            );
          })}
        </div>
      </div>
      {edges.end ? arrow(1, scrollRightLabel) : null}
      {trailing ? <div className="rk-fused__trailing">{trailing}</div> : null}
    </div>
  );
}
