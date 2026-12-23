// Sidebar shell state: the toggle event, the persisted width, the folder being searched, and the
// width drag (pointer and keyboard).
import { documentEvent } from "@rightkit/document-core/host";
import {
  useEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type PointerEvent as ReactPointerEvent,
} from "react";
import { usePersistedState } from "@rightkit/react-shell/react";
import { loadExplorerPersisted, saveExplorerPersisted } from "./sidebar/explorer/explorerState.js";

const SIDEBAR_DEFAULT_WIDTH = 256;
export const SIDEBAR_MIN_WIDTH = 224;
export const SIDEBAR_MAX_WIDTH = 420;
const SIDEBAR_COLLAPSE_WIDTH = 80;

function parseSidebarWidth(raw: string) {
  const stored = Number(raw);
  if (!Number.isFinite(stored)) return SIDEBAR_DEFAULT_WIDTH;
  return Math.max(SIDEBAR_MIN_WIDTH, Math.min(SIDEBAR_MAX_WIDTH, stored));
}

export function useSidebarModel(setOpen: (next: boolean | ((previous: boolean) => boolean)) => void) {
  const widthDrag = useRef<{
    pointerId: number;
    startX: number;
    startWidth: number;
    lastWidth?: number;
  } | null>(null);
  const [savedWidth, saveWidth] = usePersistedState<number | null>("vr.sidebar.width", null, {
    parse: parseSidebarWidth,
    serialize: String,
  });
  const [mirrorWidth, setMirrorWidth] = useState(SIDEBAR_DEFAULT_WIDTH);
  // Folder whose text search replaces the explorer tree; null shows the tree. Lives here so the
  // collapsed rail and the expanded panel share it.
  const [searchFolder, setSearchFolder] = useState<string | null>(null);
  const [dragWidth, setDragWidth] = useState<number | null>(null);
  const sidebarWidth = dragWidth ?? savedWidth ?? mirrorWidth;

  // Ctrl+\ (App dispatches this) toggles the sidebar from anywhere in the app.
  useEffect(() => {
    const toggle = () => setOpen((o) => !o);
    window.addEventListener(documentEvent("toggle-sidebar"), toggle);
    return () => window.removeEventListener(documentEvent("toggle-sidebar"), toggle);
  }, [setOpen]);

  // Hydrate the width from the explorer settings mirror only when localStorage has nothing —
  // localStorage always wins so a migrated/reset profile can't stomp the fast path.
  useEffect(() => {
    if (savedWidth !== null) return;
    let live = true;
    void loadExplorerPersisted().then((persisted) => {
      if (!live) return;
      if (persisted.width >= SIDEBAR_MIN_WIDTH && persisted.width <= SIDEBAR_MAX_WIDTH) {
        setMirrorWidth(persisted.width);
      }
    });
    return () => {
      live = false;
    };
  }, [savedWidth]);

  const startWidthResize = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    widthDrag.current = {
      pointerId: event.pointerId,
      startX: event.clientX,
      startWidth: sidebarWidth,
    };
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
  };

  useEffect(() => {
    const onMove = (event: PointerEvent) => {
      const drag = widthDrag.current;
      if (!drag || event.pointerId !== drag.pointerId) return;
      const raw = drag.startWidth + event.clientX - drag.startX;
      if (raw <= SIDEBAR_COLLAPSE_WIDTH) {
        setOpen(false);
        return;
      }
      const next = Math.max(SIDEBAR_MIN_WIDTH, Math.min(SIDEBAR_MAX_WIDTH, raw));
      setDragWidth(next);
      drag.lastWidth = next;
    };
    const finish = (event: PointerEvent) => {
      const drag = widthDrag.current;
      if (!drag || event.pointerId !== drag.pointerId) return;
      widthDrag.current = null;
      if (drag.lastWidth !== undefined) {
        const width = Math.round(drag.lastWidth);
        saveWidth(width);
        saveExplorerPersisted({ width });
        setDragWidth(null);
      }
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
    };
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", finish);
    window.addEventListener("pointercancel", finish);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", finish);
      window.removeEventListener("pointercancel", finish);
      if (widthDrag.current) {
        document.body.style.cursor = "";
        document.body.style.userSelect = "";
      }
      widthDrag.current = null;
    };
  }, [saveWidth, setOpen]);

  return { sidebarWidth, startWidthResize, searchFolder, setSearchFolder };
}

export function resizeSidebarFromKey(
  event: ReactKeyboardEvent<HTMLDivElement>,
  startWidthResize: (event: ReactPointerEvent<HTMLDivElement>) => void,
) {
  // Arrow keys resize through the SAME drag state machine the pointer path uses:
  // a plain-object pointerdown (its currentTarget lacks setPointerCapture, so the
  // capture call is skipped), then real pointermove/pointerup events so the window
  // listeners apply, clamp, and persist the delta exactly as a mouse drag would.
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  if (typeof PointerEvent === "undefined") return;
  event.preventDefault();
  const step = event.key === "ArrowRight" ? 16 : -16;
  const x = event.currentTarget.getBoundingClientRect().left;
  startWidthResize({
    preventDefault() {},
    currentTarget: {},
    pointerId: -1,
    clientX: x,
  } as unknown as ReactPointerEvent<HTMLDivElement>);
  window.dispatchEvent(
    new PointerEvent("pointermove", { pointerId: -1, clientX: x + step }),
  );
  window.dispatchEvent(new PointerEvent("pointerup", { pointerId: -1 }));
}
