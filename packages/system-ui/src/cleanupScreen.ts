// The logic of the Cleanup screen: the scan, the history, what is selected, moving to the Trash and restoring.
// An app renders these hooks with its own markup and wording; the note wording comes in as CleanupNotes.
import { useEffect, useMemo, useRef, useState } from "react";
import {
  api,
  isStale,
  type ChromeSnapshots,
  type CleanupActivity as Activity,
  type CleanupActivityItem,
  type CleanupApplyResult,
  type CleanupFinding as Finding,
  type CleanupReport as Report,
  type CleanupRestoreResult,
  type CleanupVolumeFree,
} from "./api.js";
import { readKept, writeKept } from "./kept.js";

const KEPT_SELECTED = "cleanup.selected";
const KEPT_BOUNDS = "cleanup.bounds";
export type MoveBound = "lower" | "upper";

/** How many rows of a group show before "show more". */
export const ROW_PAGE = 200;

export type CleanupPane = "findings" | "history";
export type CleanupNote = { tone: "ok" | "warn" | "error"; text: string; detail?: string };

/** A path as the screen shows it: the home folder becomes "~". */
export const shortPath = (path: string) => path.replace(/^\/Users\/[^/]+/, "~");

/** Keeps the start and the end of a long text, so the result has `max` characters. */
export function middleEllipsis(text: string, max: number): string {
  if (text.length <= max) return text;
  const head = Math.ceil((max - 1) / 2);
  const tail = Math.floor((max - 1) / 2);
  return `${text.slice(0, head)}…${text.slice(text.length - tail)}`;
}

/** Whether a sum of finding sizes is a floor, a ceiling or exact (null). A partial size wins. */
export const sizeBound = (xs: readonly Pick<Finding, "partial" | "upper_bound">[]): MoveBound | null =>
  xs.some((f) => f.partial) ? "lower" : xs.some((f) => f.upper_bound) ? "upper" : null;

export const sizeTotal = (xs: readonly Finding[]) => ({ bytes: xs.reduce((n, f) => n + f.bytes, 0), bound: sizeBound(xs) });

const skippedLines = (skipped: CleanupApplyResult["skipped"]) => skipped.map((s) => `${shortPath(s.path)}: ${s.reason}`);

/** How a move or a restore ended: some items were skipped, all went through with warnings, or all went through. */
export function moveOutcome(result: CleanupApplyResult | CleanupRestoreResult) {
  const warnings = result.warnings ?? [];
  const kind: "partly" | "warned" | "done" = result.skipped.length ? "partly" : warnings.length ? "warned" : "done";
  return { kind, skipped: skippedLines(result.skipped), warnings };
}

/** The words of the note after a move; sizes are in bytes. */
export interface MovedNoteWords {
  done(bytes: number, items: number): string;
  partly(bytes: number, items: number, skipped: number): string;
  warned(bytes: number, items: number): string;
  /** One drive's free space before and after; the lines are followed by `freeSpaceCaveat`. */
  freeSpaceLine(volume: CleanupVolumeFree): string;
  freeSpaceCaveat: string;
}

/** The note after a move: a clean one reports the free space, any other lists what was skipped and the warnings. */
export function movedNote(result: CleanupApplyResult, words: MovedNoteWords): CleanupNote {
  const { kind, skipped, warnings } = moveOutcome(result);
  const { moved_bytes: size, moved_items: items } = result;
  if (kind === "done") {
    const freed = result.free_space ?? [];
    const detail = freed.length ? `${freed.map((v) => words.freeSpaceLine(v)).join(" ")} ${words.freeSpaceCaveat}` : undefined;
    return { tone: "ok", text: words.done(size, items), detail };
  }
  const text = kind === "partly" ? words.partly(size, items, skipped.length) : words.warned(size, items);
  return { tone: "warn", text, detail: [...skipped, ...warnings].join("\n") };
}

/** The note after a restore. The skipped items are listed beside the move itself, so only the warnings are here. */
export function restoredNote(result: CleanupRestoreResult, words: Pick<MovedNoteWords, "done" | "partly" | "warned">): CleanupNote {
  const { kind, skipped, warnings } = moveOutcome(result);
  const { restored_bytes: size, restored_items: items } = result;
  if (kind === "done") return { tone: "ok", text: words.done(size, items) };
  const text = kind === "partly" ? words.partly(size, items, skipped.length) : words.warned(size, items);
  return { tone: "warn", text, detail: warnings.join("\n") };
}

export type MovedItemState = "restored" | "interrupted" | "inTrash" | "gone";

export const movedItemState = (i: CleanupActivityItem): MovedItemState =>
  i.restored ? "restored" : i.interrupted ? "interrupted" : i.trash_path ? "inTrash" : "gone";

/** What a past move still holds: items not restored yet, and whether any of them can be. */
export function restoreState(a: Activity) {
  const left = a.items.filter((i) => !i.restored);
  return { left: left.length, restored: a.items.length - left.length, canRestore: left.some((i) => movedItemState(i) === "inTrash") };
}

/** The restore button of a past move; null when the move holds nothing. `issue` is why the last restore left items. */
export function restoreControl(a: Activity, issue: string | undefined, busy: boolean): { action: "retry" | "restored" | "restore"; disabled: boolean } | null {
  if (a.items.length === 0) return null;
  const { left, canRestore } = restoreState(a);
  return { action: issue ? "retry" : left === 0 ? "restored" : "restore", disabled: busy || !canRestore };
}

/** The items of a past move whose outcome is not confirmed and which were not restored. */
export const interruptedItems = (a: Pick<Activity, "items">): CleanupActivityItem[] => a.items.filter((i) => !i.restored && i.interrupted);

/** What a past move has to warn about: it was interrupted, items were left unconfirmed or items were skipped. */
export function runProblems(a: Pick<Activity, "unknown" | "skipped" | "recovered">): { interrupted: boolean; unknown: number; skipped: number } | null {
  const unknown = a.unknown ?? 0;
  const skipped = a.skipped ?? 0;
  const interrupted = a.recovered === true;
  return interrupted || unknown > 0 || skipped > 0 ? { interrupted, unknown, skipped } : null;
}

/** Which way a drive's free space moved, and by how much. */
export function freeSpaceChange(v: Pick<CleanupVolumeFree, "before_available" | "after_available">): { direction: "more" | "less" | "none"; bytes: number } {
  const change = v.after_available - v.before_available;
  return { direction: change > 0 ? "more" : change < 0 ? "less" : "none", bytes: Math.abs(change) };
}

export function selectionOf(xs: readonly Finding[], selected: ReadonlySet<string>) {
  const count = xs.filter((f) => selected.has(f.id)).length;
  return { checked: count === xs.length, indeterminate: count > 0 && count < xs.length };
}

/** The change since the last count (null when there is none to show) and the size claim the reading supports. */
export function snapshotReading(info: ChromeSnapshots): { change: number | null; claim: "apparent" | "nothing" | "gain" } {
  return {
    change: info.since_at != null && info.since_count != null ? info.count - info.since_count || null : null,
    claim: !info.reclaimable_known ? "apparent" : info.reclaimable_bytes === 0 ? "nothing" : "gain",
  };
}

const movable = (f: Finding) =>
  f.eligible && f.action === "Move to Trash" && (f.risk === "safe" || f.risk === "review") && !!f.dev && !!f.ino;

const bySize = (a: Finding, b: Finding) => b.bytes - a.bytes;

/** The note the app shows after a move and after a restore. The wording is the app's. */
export interface CleanupNotes {
  moved: (result: CleanupApplyResult) => CleanupNote;
  restored: (result: CleanupRestoreResult) => CleanupNote;
}

/** The findings, the history, the selection and the move and restore flows of the Cleanup screen. */
export function useCleanupScreen({ autoScan = true, notes }: { autoScan?: boolean; notes: CleanupNotes }) {
  const [report, setReport] = useState<Report | null>(null);
  const [history, setHistory] = useState<Activity[]>([]);
  const [historyWarnings, setHistoryWarnings] = useState<string[]>([]);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const kept = useRef<string[] | null>(readKept<string[]>(KEPT_SELECTED));
  const [pending, setPending] = useState<Finding[] | null>(null);
  const [pane, setPane] = useState<CleanupPane>("findings");
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<CleanupNote | null>(null);
  const [restoreIssue, setRestoreIssue] = useState<Record<string, string>>({});
  const [bounds, setBounds] = useState<Record<string, MoveBound>>(() => readKept<Record<string, MoveBound>>(KEPT_BOUNDS) ?? {});
  const [shown, setShown] = useState<Record<string, number>>({});
  const limit = (title: string) => shown[title] ?? ROW_PAGE;
  const seeded = useRef(false);
  const scanning = useRef(false);
  const again = useRef(false);

  useEffect(() => {
    if (!seeded.current) return;
    writeKept(KEPT_SELECTED, selected.size ? [...selected] : null);
  }, [selected]);

  const mutating = useRef(false);
  const run = async (work: () => Promise<void>) => {
    if (mutating.current) return;
    mutating.current = true;
    setBusy(true);
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(String(e));
    } finally {
      mutating.current = false;
      setBusy(false);
    }
  };

  const show = (next: Report) => {
    const first = !seeded.current;
    seeded.current = true;
    setReport(next);
    const now = next.findings.filter(movable);
    const restored = first ? kept.current : null;
    if (first) kept.current = null;
    setSelected((prev) =>
      first
        ? restored
          ? new Set(now.filter((f) => restored.includes(f.id)).map((f) => f.id))
          : new Set(now.filter((f) => f.preselected).map((f) => f.id))
        : new Set(now.filter((f) => prev.has(f.id)).map((f) => f.id)),
    );
    setPending((reviewed) => {
      if (!reviewed) return null;
      const current = new Map(now.map((finding) => [finding.id, finding]));
      return reviewed.every((finding) => JSON.stringify(current.get(finding.id)) === JSON.stringify(finding))
        ? reviewed
        : null;
    });
  };

  const refresh = async () => {
    if (scanning.current) {
      again.current = true;
      return;
    }
    scanning.current = true;
    setRefreshing(true);
    setError(null);
    try {
      do {
        again.current = false;
        show(await api.cleanupScan());
      } while (again.current);
    } catch (e) {
      setError(String(e));
    } finally {
      scanning.current = false;
      setRefreshing(false);
    }
  };

  const loadHistory = () =>
    api.cleanupHistory()
      .then((next) => {
        setHistory(next.actions);
        setHistoryWarnings(next.warnings);
        setHistoryError(null);
      })
      .catch((e) => setHistoryError(String(e)));

  useEffect(() => {
    void loadHistory();
    api.cleanupCached()
      .then((saved) => {
        if (saved) show(saved);
        if (autoScan && (!saved || isStale(saved.scanned_at))) void refresh();
      })
      .catch(() => { if (autoScan) void refresh(); });
  }, []);

  const all = report?.findings ?? [];
  const eligible = all.filter(movable);
  const safe = eligible.filter((f) => f.risk === "safe").sort(bySize);
  const review = eligible.filter((f) => f.risk === "review").sort(bySize);
  const held = all.filter((f) => !movable(f)).sort(bySize);
  const chosen = useMemo(() => eligible.filter((f) => selected.has(f.id)), [report, selected]);
  const byCategory = useMemo(() => {
    const groups = new Map<string, Finding[]>();
    for (const f of all) groups.set(f.category, [...(groups.get(f.category) ?? []), f]);
    return [...groups.entries()]
      .map(([category, xs]) => ({
        category,
        xs,
        bytes: xs.reduce((s, f) => s + f.bytes, 0),
        safety: [...new Set(xs.map((f) => f.safety).filter(Boolean))].join(", "),
      }))
      .sort((a, b) => b.bytes - a.bytes);
  }, [report]);

  const heading: "looking" | "nothing" | "canGo" = !report ? "looking" : eligible.length === 0 ? "nothing" : "canGo";
  /** True when any size on the screen is only a floor. */
  const partial = all.some((f) => f.partial);
  /** The next page of a group of `total` rows; null when every row shows. */
  const pageMore = (title: string, total: number) => {
    const at = limit(title);
    if (total <= at) return null;
    return { shown: at, next: Math.min(ROW_PAGE, total - at), show: () => setShown((s) => ({ ...s, [title]: at + ROW_PAGE })) };
  };

  const toggle = (id: string) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const freeable = eligible.filter((f) => f.risk === "safe" || f.rule_id === "chrome-signing-copies");
  const freeUp = () => setSelected(new Set(freeable.map((f) => f.id)));

  const toggleGroup = (xs: Finding[], on: boolean) =>
    setSelected((prev) => {
      const next = new Set(prev);
      xs.forEach((f) => (on ? next.add(f.id) : next.delete(f.id)));
      return next;
    });

  const move = (picked: Finding[]) => {
    setPending(null);
    return run(async () => {
      const sent = picked.filter(movable);
      const result = await api.cleanupApply(sent);
      if (result.activity_id) {
        const bound = sizeBound(sent);
        if (bound) {
          const next = { ...bounds, [result.activity_id]: bound };
          setBounds(next);
          writeKept(KEPT_BOUNDS, next);
        }
      }
      setNote(notes.moved(result));
      const left = new Set(result.skipped.map((s) => s.path));
      const gone = new Set(sent.filter((f) => !left.has(f.path)).map((f) => f.id));
      setReport((prev) => (prev ? { ...prev, findings: prev.findings.filter((f) => !gone.has(f.id)) } : prev));
      setSelected((prev) => new Set([...prev].filter((id) => !gone.has(id))));
      await loadHistory();
      void refresh();
    });
  };

  const restore = (id: string) =>
    run(async () => {
      setRestoreIssue((prev) => {
        const next = { ...prev };
        delete next[id];
        return next;
      });
      const result = await api.cleanupRestore(id);
      const detail = skippedLines(result.skipped).join("\n");
      if (result.skipped.length) setRestoreIssue((prev) => ({ ...prev, [id]: detail }));
      setNote(notes.restored(result));
      await loadHistory();
      void refresh();
    });

  return {
    report,
    history,
    historyWarnings,
    historyError,
    selected,
    pending,
    setPending,
    pane,
    setPane,
    busy,
    refreshing,
    error,
    note,
    restoreIssue,
    bounds,
    limit,
    setShown,
    heading,
    partial,
    pageMore,
    eligible,
    safe,
    review,
    held,
    chosen,
    byCategory,
    freeable,
    freeUp,
    toggle,
    toggleGroup,
    move,
    restore,
    refresh,
  };
}
