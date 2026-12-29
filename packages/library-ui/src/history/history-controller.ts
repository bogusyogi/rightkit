// The logic behind a delivery history a host draws itself: date ranges, day groups, the paged and filtered query, the app
// filter, selection, copy, correction, deletion and export. The host's commands read and write the store and check every
// write; wording, markup and file names are the host's. Imports only `react` and the delivery row rules.
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { startOfLocalDay } from "../calendar.js";
import type { DeliveryRecordLike } from "./delivery-row.js";

export type DateKey = "all" | "today" | "yesterday" | "week" | "month";

export const startOfDay = (ms: number): number => startOfLocalDay(ms);

export function dateRange(key: DateKey, now = Date.now()): { from: number | null; until: number | null } {
  const today = startOfLocalDay(now);
  switch (key) {
    case "today": return { from: today, until: null };
    case "yesterday": return { from: startOfLocalDay(now, -1), until: today };
    case "week": return { from: startOfLocalDay(now, -6), until: null };
    case "month": return { from: startOfLocalDay(now, -29), until: null };
    default: return { from: null, until: null };
  }
}

export function dayLabel(ms: number, words: { today: string; yesterday: string }, locale?: string, now = Date.now()): string {
  const today = startOfLocalDay(now);
  const yesterday = startOfLocalDay(now, -1);
  const day = startOfLocalDay(ms);
  if (day === today) return words.today;
  if (day === yesterday) return words.yesterday;
  return new Date(ms).toLocaleDateString(locale, { weekday: "long", month: "short", day: "numeric" });
}

export function clipLabel(ms: number | null | undefined): string {
  if (!ms || ms < 1000) return "";
  const seconds = Math.round(ms / 1000);
  return seconds < 60 ? `${seconds}s` : `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

export const wordCount = (text: string): number => text.trim().split(/\s+/).filter(Boolean).length;

export type ExportFormat = "json" | "md" | "txt" | "csv";

export interface ExportRow {
  time: string;
  app: string;
  status: string;
  text: string;
  original: string;
}

const csvCell = (value: string): string => `"${value.replace(/"/g, '""')}"`;

export function exportRows(rows: readonly ExportRow[], format: ExportFormat): string {
  if (format === "json") return JSON.stringify(rows, null, 2);
  if (format === "csv") {
    return [["time", "app", "status", "text", "original"].join(","), ...rows.map((r) => [r.time, r.app, r.status, r.text, r.original].map(csvCell).join(","))].join("\r\n");
  }
  if (format === "md") return rows.map((r) => `## ${r.time} · ${r.app}\n\n${r.text}\n`).join("\n");
  return rows.map((r) => `[${r.time}] ${r.app}\n${r.text}\n`).join("\n");
}

export function groupByDay<R extends { delivered_at_ms: number }>(items: readonly R[]): { key: number; rows: R[] }[] {
  const out: { key: number; rows: R[] }[] = [];
  for (const row of items) {
    const day = startOfDay(row.delivered_at_ms);
    const last = out[out.length - 1];
    if (last && last.key === day) last.rows.push(row);
    else out.push({ key: day, rows: [row] });
  }
  return out;
}

export interface HistoryWindowQuery {
  search: string;
  from_ms: number | null;
  until_ms: number | null;
  app: string;
  cancelled_only: boolean;
  offset: number;
  limit: number;
}

export interface HistoryWindowPage<R> {
  items: R[];
  total: number;
  has_more: boolean;
}

/** Every record from `from` on, read `pageSize` at a time for at most `maxPages`. */
export async function collectSince<R>(
  query: (query: HistoryWindowQuery) => Promise<HistoryWindowPage<R>>,
  from: number | null,
  pageSize = 200,
  maxPages = 25,
): Promise<R[]> {
  const all: R[] = [];
  for (let page = 0; page < maxPages; page += 1) {
    const result = await query({ search: "", from_ms: from, until_ms: null, app: "", cancelled_only: false, offset: all.length, limit: pageSize });
    all.push(...result.items);
    if (!result.has_more || result.items.length === 0) break;
  }
  return all;
}

export interface HistoryStats {
  /** Null while unread or after a failed read. The same for the two below. */
  wordsToday: number | null;
  dictationsWeek: number | null;
  terms: number | null;
}

/** Words dictated today, dictations of the last seven days without the cancelled ones, and the size of the vocabulary.
 *  The same object until a reading or `knownTerms` changes. */
export function useHistoryStats<R extends DeliveryRecordLike>(
  client: {
    query(query: HistoryWindowQuery): Promise<HistoryWindowPage<R>>;
    terms(): Promise<readonly unknown[]>;
    isCancelled(row: R): boolean;
  },
  active: boolean,
  revision: number,
  /** The vocabulary's size where the host already knows it; it wins over the one read. */
  knownTerms?: number | null,
): HistoryStats {
  const latest = useRef(client);
  latest.current = client;
  const [stats, setStats] = useState<HistoryStats>({ wordsToday: null, dictationsWeek: null, terms: null });
  useEffect(() => {
    if (!active) return;
    let stale = false;
    const put = (part: Partial<HistoryStats>) => { if (!stale) setStats((s) => ({ ...s, ...part })); };
    const host = latest.current;
    void collectSince(host.query, dateRange("week").from).then(
      (all) => {
        const items = all.filter((item) => !host.isCancelled(item));
        const today = startOfDay(Date.now());
        put({
          wordsToday: items.filter((item) => item.delivered_at_ms >= today).reduce((sum, item) => sum + wordCount(item.transcript), 0),
          dictationsWeek: items.length,
        });
      },
      () => put({ wordsToday: null, dictationsWeek: null }),
    );
    void host.terms().then((terms) => put({ terms: terms.length }), () => put({ terms: null }));
    return () => { stale = true; };
  }, [active, revision]);
  return useMemo(() => ({ ...stats, terms: knownTerms ?? stats.terms }), [stats, knownTerms]);
}

/** While `active`, calls `changed` for every event of the given registrations. Keep `listeners` stable (module level). */
export function useHistoryChanges(active: boolean, listeners: readonly ((onChange: () => void) => Promise<() => void>)[], changed: () => void): void {
  const latest = useRef(changed);
  latest.current = changed;
  useEffect(() => {
    if (!active) return;
    const stops = listeners.map((listen) => listen(() => latest.current()));
    return () => {
      stops.forEach((stop) => void stop.then((off) => off(), () => undefined));
    };
  }, [active, listeners]);
}

export interface HistoryExportClient {
  /** The save dialog; no path when it was cancelled. */
  pickPath(options: { defaultPath: string; filters?: { name: string; extensions: string[] }[] }): Promise<string | null | undefined>;
  /** Resolves the number of exported records. */
  exportAll(path: string): Promise<number>;
  writeText(path: string, contents: string): Promise<unknown>;
  exportDiagnostics(path: string): Promise<unknown>;
}

export type HistoryExportOutcome =
  | { kind: "exportedAll" | "exportedSelected"; count: number }
  | { kind: "diagnosticsExported" }
  | { kind: "exportFailed" | "diagnosticsFailed"; reason: unknown };

/** The save-dialog exports of a history. `names` are file name prefixes; the day (UTC) and the extension follow. A cancelled dialog reports nothing. */
export function createHistoryExport(client: HistoryExportClient, names: { history: string; diagnostics: string }) {
  const dated = (prefix: string, extension: string) => `${prefix}-${new Date().toISOString().slice(0, 10)}.${extension}`;
  return {
    /** `selected` is null to export everything. */
    async run(format: { name: string; extension: string }, selected: { count: number; contents: () => string } | null): Promise<HistoryExportOutcome | null> {
      try {
        const path = await client.pickPath({
          defaultPath: dated(names.history, format.extension),
          filters: [{ name: format.name, extensions: [format.extension] }],
        });
        if (!path) return null;
        if (!selected) return { kind: "exportedAll", count: await client.exportAll(path) };
        await client.writeText(path, selected.contents());
        return { kind: "exportedSelected", count: selected.count };
      } catch (reason) {
        return { kind: "exportFailed", reason };
      }
    },
    async diagnostics(): Promise<HistoryExportOutcome | null> {
      try {
        const path = await client.pickPath({ defaultPath: dated(names.diagnostics, "txt") });
        if (!path) return null;
        await client.exportDiagnostics(path);
        return { kind: "diagnosticsExported" };
      } catch (reason) {
        return { kind: "diagnosticsFailed", reason };
      }
    },
  };
}

export interface DeliveryHistoryClient<R, T, V> {
  query(query: HistoryWindowQuery): Promise<HistoryWindowPage<R>>;
  copy(text: string): Promise<unknown>;
  /** Resolves false when the record is gone. */
  update(id: string, text: string): Promise<boolean>;
  remove(id: string): Promise<unknown>;
  repaste(): Promise<unknown>;
  retention(): Promise<T>;
  recovery(): Promise<V | null>;
}

export interface DeliveryHistoryOptions<R> {
  /** The app filter's key and label for a row, or null for a row that has no app of its own. */
  appOption(row: R): [string, string] | null;
  isLocal(row: R): boolean;
  /** Bump to read again. */
  revision: number;
  /** The host's notification that records changed. */
  changed(): void;
  /** Rows read per page. Default 50. */
  pageSize?: number;
}

export type ListKind = "dictations" | "cancelled";

export type HistoryOutcome =
  | { kind: "moreFailed" | "copyFailed" | "fixFailed" | "repasteFailed"; reason: unknown }
  | { kind: "fixSaved" | "fixGone" | "repasted" }
  | { kind: "deleted"; count: number }
  | { kind: "deleteFailed"; count: number; reason: unknown };

export function useDeliveryHistory<R extends DeliveryRecordLike, T, V>(
  client: DeliveryHistoryClient<R, T, V>,
  options: DeliveryHistoryOptions<R>,
  report: (outcome: HistoryOutcome) => void,
) {
  const latest = useRef({ client, options, report });
  latest.current = { client, options, report };
  const { revision } = options;
  const pageSize = options.pageSize ?? 50;

  const [list, setList] = useState<ListKind>("dictations");
  const [search, setSearch] = useState("");
  const [term, setTerm] = useState("");
  const [app, setApp] = useState("");
  const [date, setDate] = useState<DateKey>("all");
  const [select, setSelect] = useState(false);
  const [picked, setPicked] = useState<ReadonlySet<string>>(new Set());
  const [items, setItems] = useState<R[]>([]);
  const [total, setTotal] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<unknown>(null);
  const [loadingMore, setLoadingMore] = useState(false);
  const [cancelled, setCancelled] = useState<number | null>(null);
  const [apps, setApps] = useState<ReadonlyMap<string, string>>(new Map());
  const [original, setOriginal] = useState<Record<string, boolean>>({});
  const [editing, setEditing] = useState<R | null>(null);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [deleting, setDeleting] = useState<R[] | null>(null);
  const [copied, setCopied] = useState<string | null>(null);
  const [retention, setRetention] = useState<T | null>(null);
  const [recovery, setRecovery] = useState<V | null>(null);
  const request = useRef(0);
  // How many rows of the current query are on screen: a reload reads that many again, so picked rows
  // further down stay in the list.
  const shown = useRef({ queryFor: null as unknown, count: 0 });

  useEffect(() => {
    const timer = window.setTimeout(() => setTerm(search.trim()), 250);
    return () => window.clearTimeout(timer);
  }, [search]);

  const rememberApps = useCallback((rows: readonly R[]) => {
    setApps((known) => {
      const next = new Map(known);
      for (const row of rows) {
        const option = latest.current.options.appOption(row);
        if (option) next.set(option[0], option[1]);
      }
      return next.size === known.size ? known : next;
    });
  }, []);

  const queryFor = useCallback((offset: number): HistoryWindowQuery => {
    const range = dateRange(date);
    return { search: term, from_ms: range.from, until_ms: range.until, app, cancelled_only: list === "cancelled", offset, limit: pageSize };
  }, [app, date, list, term, pageSize]);

  const load = useCallback(() => {
    const mine = ++request.current;
    setStatus((s) => (s === "ready" ? s : "loading"));
    const wanted = shown.current.queryFor === queryFor ? shown.current.count : 0;
    const readShown = async () => {
      let page = await latest.current.client.query(queryFor(0));
      const items = [...page.items];
      while (items.length < wanted && page.has_more && page.items.length > 0 && mine === request.current) {
        page = await latest.current.client.query(queryFor(items.length));
        items.push(...page.items);
      }
      return { ...page, items };
    };
    readShown().then(
      (page) => {
        if (mine !== request.current) return;
        shown.current = { queryFor, count: page.items.length };
        setItems(page.items);
        setTotal(page.total);
        setHasMore(page.has_more);
        setError(null);
        setStatus("ready");
        rememberApps(page.items);
      },
      (reason: unknown) => {
        if (mine !== request.current) return;
        setError(reason);
        setStatus("error");
      },
    );
  }, [queryFor, rememberApps]);

  useEffect(() => {
    load();
  }, [load, revision]);

  useEffect(() => {
    let stale = false;
    const host = latest.current.client;
    host.query({ search: "", from_ms: null, until_ms: null, app: "", cancelled_only: true, offset: 0, limit: 1 }).then(
      (page) => { if (!stale) setCancelled(page.total); },
      () => { if (!stale) setCancelled(null); },
    );
    const { from } = dateRange("month");
    host.query({ search: "", from_ms: from, until_ms: null, app: "", cancelled_only: false, offset: 0, limit: 200 }).then(
      (page) => { if (!stale) rememberApps(page.items); },
      () => undefined,
    );
    host.retention().then(
      (value) => { if (!stale) setRetention(() => value); },
      () => undefined,
    );
    host.recovery().then(
      (value) => { if (!stale) setRecovery(() => value); },
      () => { if (!stale) setRecovery(null); },
    );
    return () => { stale = true; };
  }, [revision, rememberApps]);

  useEffect(() => {
    setSelect(false);
    setPicked(new Set());
  }, [list]);

  const loadMore = () => {
    const mine = request.current;
    setLoadingMore(true);
    latest.current.client.query(queryFor(items.length)).then(
      (page) => {
        if (mine !== request.current) return;
        shown.current = { queryFor, count: items.length + page.items.length };
        setItems((current) => {
          const seen = new Set(current.map((row) => row.delivery_id));
          return [...current, ...page.items.filter((row) => !seen.has(row.delivery_id))];
        });
        setHasMore(page.has_more);
        setTotal(page.total);
        rememberApps(page.items);
      },
      (reason: unknown) => latest.current.report({ kind: "moreFailed", reason }),
    ).finally(() => setLoadingMore(false));
  };

  const showsOriginal = (row: R): boolean => original[row.delivery_id] === true && !!row.raw_transcript;
  const shownText = (row: R): string => (showsOriginal(row) && row.raw_transcript ? row.raw_transcript : row.transcript);

  const copy = (row: R) => {
    latest.current.client.copy(shownText(row)).then(
      () => {
        setCopied(row.delivery_id);
        window.setTimeout(() => setCopied((id) => (id === row.delivery_id ? null : id)), 1400);
      },
      (reason: unknown) => latest.current.report({ kind: "copyFailed", reason }),
    );
  };

  const startFix = (row: R) => {
    setDraft(shownText(row));
    setEditing(() => row);
  };

  const saveFix = () => {
    if (!editing || !draft.trim()) return;
    setSaving(true);
    latest.current.client.update(editing.delivery_id, draft.trim()).then(
      (found) => {
        setEditing(null);
        latest.current.report({ kind: found ? "fixSaved" : "fixGone" });
        latest.current.options.changed();
      },
      (reason: unknown) => latest.current.report({ kind: "fixFailed", reason }),
    ).finally(() => setSaving(false));
  };

  const confirmDelete = async () => {
    const rows = deleting;
    setDeleting(null);
    if (!rows) return;
    const results = await Promise.allSettled(rows.map((row) => latest.current.client.remove(row.delivery_id)));
    const failed = results.filter((r): r is PromiseRejectedResult => r.status === "rejected");
    setPicked(new Set());
    setSelect(false);
    latest.current.report(
      failed.length > 0 ? { kind: "deleteFailed", count: failed.length, reason: failed[0]?.reason } : { kind: "deleted", count: rows.length },
    );
    latest.current.options.changed();
  };

  const repasteLast = () => {
    latest.current.client.repaste().then(
      () => latest.current.report({ kind: "repasted" }),
      (reason: unknown) => latest.current.report({ kind: "repasteFailed", reason }),
    );
  };

  const groups = useMemo(() => groupByDay(items), [items]);
  const localItems = useMemo(() => items.filter((row) => latest.current.options.isLocal(row)), [items]);
  const selectedItems = useMemo(() => items.filter((row) => picked.has(row.delivery_id)), [items, picked]);
  const appOptions = useMemo(() => [...apps.entries()].sort((a, b) => a[1].localeCompare(b[1])), [apps]);
  const allPicked = picked.size === localItems.length;

  return {
    list, setList, search, setSearch, app, setApp, date, setDate,
    filtered: app !== "" || date !== "all" || term !== "",
    appLabel: app === "" ? null : apps.get(app) ?? app,
    appOptions, items, groups, total, hasMore, status, error, load, loadMore, loadingMore, cancelled, retention, recovery,
    original, showsOriginal, shownText,
    toggleOriginal: (id: string) => setOriginal((m) => ({ ...m, [id]: !m[id] })),
    copied, copy,
    editing, draft, setDraft, saving, startFix, saveFix, cancelFix: () => setEditing(null),
    deleting, requestDelete: (rows: R[]) => setDeleting(rows), cancelDelete: () => setDeleting(null), confirmDelete,
    repasteLast,
    select, picked, selectedItems,
    toggleSelecting: () => {
      setSelect((on) => !on);
      setPicked(new Set());
    },
    allPicked: allPicked && localItems.length > 0,
    toggleAll: () => setPicked(allPicked ? new Set() : new Set(localItems.map((row) => row.delivery_id))),
    togglePick: (id: string) =>
      setPicked((current) => {
        const next = new Set(current);
        if (next.has(id)) next.delete(id);
        else next.add(id);
        return next;
      }),
  };
}
