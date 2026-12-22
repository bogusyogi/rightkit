// Side-by-side documents: two open documents shown at once. The shell's `activePath` stays the single
// source of which document is active; this hook only remembers which two documents form the split and
// which side `activePath` belongs to. Activating a document outside the split replaces the active side,
// so one side is active at a time and toolbar, find, save and shortcuts keep acting on `activePath`.
// The pair and the ratio are saved to localStorage and restored on the next launch, but only once both
// documents have been restored into the open tabs.
import { useCallback, useEffect, useRef, useState } from "react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";

export type SplitSide = 0 | 1;

/** Smallest and largest share of the width the left side may take, as a fraction. */
export const SPLIT_RATIO_MIN = 0.2;
export const SPLIT_RATIO_MAX = 0.8;
const SPLIT_RATIO_DEFAULT = 0.5;
const STORAGE_KEY = "vr.split";

export function clampSplitRatio(ratio: number): number {
  if (!Number.isFinite(ratio)) return SPLIT_RATIO_DEFAULT;
  return Math.min(SPLIT_RATIO_MAX, Math.max(SPLIT_RATIO_MIN, ratio));
}

export interface SplitView {
  /** The two document paths shown side by side, left then right; null when showing one page. */
  sides: readonly [string, string] | null;
  /** Which side holds `activePath`. Meaningful only while `sides` is set. */
  activeSide: SplitSide;
  /** Left side's share of the width, between SPLIT_RATIO_MIN and SPLIT_RATIO_MAX. */
  ratio: number;
  setRatio: (ratio: number) => void;
  /** Show `path` on the right with the current document on the left; `path` becomes active. */
  openBeside: (path: string) => void;
  /** End the split. The side's document stays open; the other side becomes the single page. */
  closeSide: (side: SplitSide) => void;
}

interface SavedPair {
  left: string;
  right: string;
  ratio: number;
}

interface SplitState {
  sides: readonly [string, string] | null;
  activeSide: SplitSide;
  ratio: number;
}

/** Reads the saved pair. Anything malformed or two equal paths is treated as no saved pair. */
function readSavedPair(): SavedPair | null {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
    if (!parsed || typeof parsed !== "object") return null;
    const { left, right, ratio } = parsed as Record<string, unknown>;
    if (typeof left !== "string" || typeof right !== "string") return null;
    if (!left || !right || left === right) return null;
    return { left, right, ratio: clampSplitRatio(typeof ratio === "number" ? ratio : NaN) };
  } catch {
    return null;
  }
}

function writeSavedPair(pair: SavedPair | null): void {
  if (pair) localStorage.setItem(STORAGE_KEY, JSON.stringify(pair));
  else localStorage.removeItem(STORAGE_KEY);
}

export function useSplitView({
  openDocs,
  activePath,
  activate,
}: {
  openDocs: LoadedDocument[];
  activePath: string | null;
  activate: (path: string) => unknown;
}): SplitView {
  // The saved pair waits here until both of its documents are open; a split the user makes first drops it.
  const [initialSaved] = useState(readSavedPair);
  const pendingRef = useRef<SavedPair | null>(initialSaved);
  const [state, setState] = useState<SplitState>({
    sides: null,
    activeSide: 0,
    ratio: initialSaved?.ratio ?? SPLIT_RATIO_DEFAULT,
  });
  const { sides, activeSide, ratio } = state;
  const sidesRef = useRef(sides);
  sidesRef.current = sides;

  // Restore: once both saved documents are in the open tabs, show them as the split.
  useEffect(() => {
    const saved = pendingRef.current;
    if (!saved) return;
    const open = new Set(openDocs.map((doc) => doc.path));
    if (!open.has(saved.left) || !open.has(saved.right)) return;
    pendingRef.current = null;
    const pair: [string, string] = [saved.left, saved.right];
    const at = activePath ? pair.indexOf(activePath) : -1;
    setState({ sides: pair, activeSide: at >= 0 ? (at as SplitSide) : 0, ratio: saved.ratio });
    if (at < 0) void activate(saved.left);
    // activePath is read once here: the restore is about the documents, not about activation.
    // biome-ignore lint/correctness/useExhaustiveDependencies: restore runs when the open set changes
  }, [openDocs, activate]);

  // Activation follows the active side, and only when activePath itself changes: a document activated
  // by tab, menu or shortcut takes focus on its side, and any other document replaces the active side's.
  const lastActivePath = useRef(activePath);
  useEffect(() => {
    if (lastActivePath.current === activePath) return;
    lastActivePath.current = activePath;
    const current = sidesRef.current;
    if (!current || !activePath) return;
    const at = current.indexOf(activePath);
    if (at >= 0) {
      setState((s) => (s.sides && s.activeSide !== at ? { ...s, activeSide: at as SplitSide } : s));
      return;
    }
    setState((s) => {
      if (!s.sides || s.sides.includes(activePath)) return s;
      const next: [string, string] = [s.sides[0], s.sides[1]];
      next[s.activeSide] = activePath;
      return { ...s, sides: next };
    });
  }, [activePath]);

  // A side whose document closed ends the split, so the remaining document is a single page.
  useEffect(() => {
    if (!sides) return;
    const open = new Set(openDocs.map((doc) => doc.path));
    if (sides.every((path) => open.has(path))) return;
    setState((s) => ({ ...s, sides: null }));
  }, [openDocs, sides]);

  // Save the pair and ratio while a split is shown; drop the save when the split ends. Nothing is
  // written while a saved pair is still waiting for its documents, so a pending save survives.
  useEffect(() => {
    if (pendingRef.current) return;
    if (sides) writeSavedPair({ left: sides[0], right: sides[1], ratio });
    else writeSavedPair(null);
  }, [sides, ratio]);

  const setRatio = useCallback((next: number) => {
    setState((s) => ({ ...s, ratio: clampSplitRatio(next) }));
  }, []);

  const openBeside = useCallback(
    (path: string) => {
      if (!activePath || path === activePath) return;
      if (!openDocs.some((doc) => doc.path === path)) return;
      pendingRef.current = null;
      setState((s) => ({ ...s, sides: [activePath, path], activeSide: 1 }));
      void activate(path);
    },
    [activePath, openDocs, activate],
  );

  const closeSide = useCallback(
    (side: SplitSide) => {
      if (!sides) return;
      const remaining = sides[side === 0 ? 1 : 0];
      pendingRef.current = null;
      setState((s) => ({ ...s, sides: null }));
      if (remaining !== activePath) void activate(remaining);
    },
    [sides, activePath, activate],
  );

  return { sides, activeSide, ratio, setRatio, openBeside, closeSide };
}
