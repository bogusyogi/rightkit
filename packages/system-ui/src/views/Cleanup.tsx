import { useEffect, useMemo, useRef, useState } from "react";
import { Badge, Button, Checkbox, ConfirmDialog, Notice, SegmentedControl } from "@rightkit/react-shell/react";
import {
  api,
  type CleanupActivity as Activity,
  type CleanupFinding as Finding,
  type CleanupReport as Report,
  type CleanupVolumeFree as VolumeFree,
} from "../api.js";
import { ChevronRight } from "lucide-react";
import { ago, bytes, isStale, isWindows } from "../api.js";
import { readKept, writeKept } from "../kept.js";
import { ChromeSnapshotsLine } from "./ChromeSnapshots.js";
import { dateLocale, useSystemLabels, type SystemLabels } from "../labels.js";

const KEPT_SELECTED = "cleanup.selected";
const KEPT_BOUNDS = "cleanup.bounds";
type MoveBound = "lower" | "upper";

const shortPath = (path: string) => path.replace(/^\/Users\/[^/]+/, "~");
const trashName = (s: SystemLabels) => (isWindows ? s.cleanup.recycleBin : s.cleanup.trash);

const runWarning = (s: SystemLabels, a: Activity): string | null => {
  const parts: string[] = [];
  const unknown = a.unknown ?? 0;
  const skipped = a.skipped ?? 0;
  if (unknown > 0) parts.push(s.cleanup.couldNotBeConfirmed(s.cleanup.itemCount(unknown)));
  if (skipped > 0) parts.push(s.cleanup.itemsSkipped(s.cleanup.itemCount(skipped), skipped === 1));
  const detail = parts.join(s.cleanup.joinAnd);
  if (a.recovered) {
    const lead = s.cleanup.interruptedCleanup;
    return detail ? `${lead}; ${detail}.` : `${lead}.`;
  }
  if (!detail) return null;
  return `${detail.charAt(0).toUpperCase()}${detail.slice(1)}.`;
};

const movable = (f: Finding) =>
  f.eligible && f.action === "Move to Trash" && (f.risk === "safe" || f.risk === "review") && !!f.dev && !!f.ino;

const total = (s: SystemLabels, xs: Finding[]) => {
  const sum = xs.reduce((n, f) => n + f.bytes, 0);
  const prefix = xs.some((f) => f.partial) ? s.cleanup.atLeast : xs.some((f) => f.upper_bound) ? s.cleanup.upTo : "";
  return `${prefix}${bytes(sum)}`;
};

const facts = (s: SystemLabels, f: Finding) =>
  [f.needs_admin ? s.cleanup.needsAdmin : null, f.kind, f.safety, f.owner ? s.cleanup.fromOwner(f.owner) : null, f.last_used ? s.cleanup.lastUsed(ago(f.last_used, s.api, dateLocale())) : s.cleanup.lastUseUnknown]
    .filter(Boolean)
    .join(" · ");

const freeSpaceLine = (s: SystemLabels, v: VolumeFree) => {
  const change = v.after_available - v.before_available;
  const amount = change === 0 ? s.cleanup.noChange : `${change > 0 ? "+" : "-"}${bytes(Math.abs(change))}`;
  return s.cleanup.freeSpaceChanged(v.volume, amount);
};

const freeSpaceCaveat = (s: SystemLabels) => s.cleanup.freeSpaceCaveat(trashName(s));

type Pane = "findings" | "history";
type Note = { tone: "ok" | "warn" | "error"; text: string; detail?: string };

function GroupHead({
  title,
  xs,
  selected,
  onToggle,
  disabled,
}: {
  title: string;
  xs: Finding[];
  selected: Set<string>;
  onToggle: (on: boolean) => void;
  disabled: boolean;
}) {
  const t = useSystemLabels();
  const count = xs.filter((f) => selected.has(f.id)).length;
  return (
    <div className="ck-group-head">
      <Checkbox
        checked={count === xs.length}
        indeterminate={count > 0 && count < xs.length}
        onChange={onToggle}
        disabled={disabled}
        label={<strong aria-label={t.cleanup.selectAll(title.toLowerCase())}>{title}</strong>}
      />
      <span className="muted ck-num">{total(t, xs)}</span>
    </div>
  );
}

const ROW_PAGE = 200;

export function Cleanup({ autoScan = true }: { autoScan?: boolean }) {
  const t = useSystemLabels();
  const trash = trashName(t);
  const [report, setReport] = useState<Report | null>(null);
  const [history, setHistory] = useState<Activity[]>([]);
  const [historyWarnings, setHistoryWarnings] = useState<string[]>([]);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const kept = useRef<string[] | null>(readKept<string[]>(KEPT_SELECTED));
  const [pending, setPending] = useState<Finding[] | null>(null);
  const [pane, setPane] = useState<Pane>("findings");
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<Note | null>(null);
  const [restoreIssue, setRestoreIssue] = useState<Record<string, string>>({});
  const [bounds, setBounds] = useState<Record<string, MoveBound>>(() => readKept<Record<string, MoveBound>>(KEPT_BOUNDS) ?? {});
  const [shown, setShown] = useState<Record<string, number>>({});
  const limit = (title: string) => shown[title] ?? ROW_PAGE;
  const more = (title: string, xs: unknown[]) =>
    xs.length > limit(title) ? (
      <p className="muted">
        <Button size="sm" variant="secondary" onClick={() => setShown((s) => ({ ...s, [title]: limit(title) + ROW_PAGE }))}>
          {t.cleanup.showMore(Math.min(ROW_PAGE, xs.length - limit(title)))}
        </Button>{" "}
        {t.cleanup.shownOf(limit(title), xs.length)}
      </p>
    ) : null;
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
  const bySize = (a: Finding, b: Finding) => b.bytes - a.bytes;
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
      const warnings = result.warnings ?? [];
      if (result.activity_id) {
        const bound: MoveBound | null = sent.some((f) => f.partial) ? "lower" : sent.some((f) => f.upper_bound) ? "upper" : null;
        if (bound) {
          const next = { ...bounds, [result.activity_id]: bound };
          setBounds(next);
          writeKept(KEPT_BOUNDS, next);
        }
      }
      const detail = [...result.skipped.map((s) => `${shortPath(s.path)}: ${s.reason}`), ...warnings].join("\n");
      setNote(
        result.skipped.length
          ? {
              tone: "warn",
              text: t.cleanup.partlyMoved(bytes(result.moved_bytes), t.cleanup.itemCount(result.moved_items), trash, result.skipped.length),
              detail,
            }
          : warnings.length
            ? {
                tone: "warn",
                text: t.cleanup.movedWithWarning(trash, bytes(result.moved_bytes), t.cleanup.itemCount(result.moved_items)),
                detail,
              }
            : { tone: "ok", text: t.cleanup.moved(trash, bytes(result.moved_bytes), t.cleanup.itemCount(result.moved_items)), detail: (result.free_space ?? []).length ? `${(result.free_space ?? []).map((v) => freeSpaceLine(t, v)).join(" ")} ${freeSpaceCaveat(t)}` : undefined },
      );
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
      const detail = result.skipped.map((s) => `${shortPath(s.path)}: ${s.reason}`).join("\n");
      const warnings = result.warnings ?? [];
      if (result.skipped.length) setRestoreIssue((prev) => ({ ...prev, [id]: detail }));
      setNote(
        result.skipped.length
          ? { tone: "warn", text: t.cleanup.partlyRestored(bytes(result.restored_bytes), t.cleanup.itemCount(result.restored_items), result.skipped.length, trash), detail: warnings.join("\n") }
          : warnings.length
            ? { tone: "warn", text: t.cleanup.restoredWithWarning(bytes(result.restored_bytes), t.cleanup.itemCount(result.restored_items)), detail: warnings.join("\n") }
            : { tone: "ok", text: t.cleanup.restoredSummary(bytes(result.restored_bytes), t.cleanup.itemCount(result.restored_items)) },
      );
      await loadHistory();
      void refresh();
    });

  const group = (title: string, xs: Finding[]) =>
    xs.length === 0 ? null : (
      <section key={title} className="ck-group">
        <GroupHead title={title} xs={xs} selected={selected} onToggle={(on) => toggleGroup(xs, on)} disabled={busy} />
        {xs.slice(0, limit(title)).map((f) => (
          <div key={f.id} className="ck-row">
            <span className="ck-check">
              <Checkbox
                checked={selected.has(f.id)}
                onChange={() => toggle(f.id)}
                disabled={busy}
                label={<span className="ov-vh">{t.cleanup.selectName(f.name)}</span>}
              />
            </span>
            <details className="ck-detail">
              <summary>
                <ChevronRight size={14} strokeWidth={1.75} aria-hidden />
                <span>
                  <span className="ck-title">
                    <strong>{f.name}</strong>
                    <Badge tone={f.risk === "safe" ? "ok" : "warn"}>{f.risk === "safe" ? t.cleanup.safe : t.cleanup.review}</Badge>
                  </span>
                  <span className="muted ck-reason">{f.reason}</span>
                  <span className="muted ck-reason">{facts(t, f)}</span>
                </span>
              </summary>
              <p className="muted ck-path">{shortPath(f.path)}</p>
              <p className="muted ck-path">{f.category}</p>
            </details>
            <span className="ck-num ck-size" title={f.upper_bound ? t.cleanup.estimate : undefined}>
              {f.partial ? t.cleanup.atLeast : f.upper_bound ? t.cleanup.upTo : ""}
              {bytes(f.bytes)}
            </span>
          </div>
        ))}
        {more(title, xs)}
      </section>
    );

  const historyPane = (
    <div className="ck-card">
      <h2>{t.cleanup.movesAndRestore}</h2>
      {historyWarnings.length > 0 && (
        <Notice tone="warn">
          {historyWarnings.map((w, n) => (
            <span key={n} className="ck-lines">{w}</span>
          ))}
        </Notice>
      )}
      {history.length === 0 && <p className="muted">{t.cleanup.nothingMovedYet}</p>}
      {history.map((a) => {
        const left = a.items.filter((i) => !i.restored);
        const canRestore = left.some((i) => i.trash_path && !i.interrupted);
        const issue = restoreIssue[a.id];
        const warning = runWarning(t, a);
        return (
          <div key={a.id} className="ck-history">
            <div className="ck-history-main">
              <strong>{new Date(a.at * 1000).toLocaleString(dateLocale())}</strong>
              <span className="muted">
                {a.items.length === 0
                  ? t.cleanup.nothingWasMoved
                  : `${t.cleanup.movedTo(t.cleanup.itemCount(a.items.length), trash)} · ${bounds[a.id] === "lower" ? t.cleanup.atLeast : bounds[a.id] === "upper" ? t.cleanup.upTo : ""}${bytes(a.bytes)}`}
                {left.length < a.items.length ? ` · ${t.cleanup.restoredCount(a.items.length - left.length)}` : ""}
              </span>
              {warning && (
                <Notice tone="warn">
                  <span className="ck-lines">{warning}</span>
                </Notice>
              )}
              {(a.free_space ?? []).length > 0 && (
                <p className="muted ck-path">
                  {(a.free_space ?? []).map((v) => freeSpaceLine(t, v)).join(" ")} {freeSpaceCaveat(t)}
                </p>
              )}
              {a.items.length > 0 && (
                <details className="ck-detail ck-paths">
                  <summary>
                    <ChevronRight size={14} strokeWidth={1.75} aria-hidden />
                    <span>{t.cleanup.pathsSummary}</span>
                  </summary>
                  {a.items.map((i) => (
                    <p key={i.path} className="muted ck-path">
                      {shortPath(i.path)} · {i.restored ? t.cleanup.restoredState : i.interrupted ? t.cleanup.stateUnknown : i.trash_path ? t.cleanup.inTrash(trash) : t.cleanup.notRestorable}
                    </p>
                  ))}
                </details>
              )}
              {a.items.filter((i) => !i.restored && i.interrupted).map((i) => (
                <p key={i.path} className="muted ck-path">
                  {shortPath(i.path)}: {i.interrupted}
                </p>
              ))}
              {issue && (
                <p className="ck-issue" role="alert">
                  {t.cleanup.stayedInTrash(trash)}
                  <span className="ck-lines">{issue}</span>
                </p>
              )}
            </div>
            {a.items.length > 0 && (
              <Button size="sm" variant="secondary" onClick={() => restore(a.id)} disabled={busy || !canRestore}>
                {issue ? t.cleanup.retryRestore : left.length === 0 ? t.cleanup.restoredState : t.cleanup.restore}
              </Button>
            )}
          </div>
        );
      })}
    </div>
  );

  const heading = !report
    ? t.cleanup.lookingForWhatCanGo
    : eligible.length === 0
      ? t.cleanup.nothingToCleanUp
      : t.cleanup.canGo(total(t, eligible));

  return (
    <div className="view ck-cleanup">
      <div className="ck-head">
        <div>
          <h2>{heading}</h2>
          {report && (
            <p className="muted">
              {eligible.length > 0 ? `${t.cleanup.itemCount(eligible.length)} · ` : ""}{t.cleanup.updated(ago(report.scanned_at, t.api, dateLocale()))}
              {refreshing ? ` · ${t.cleanup.refreshing}` : ""}
            </p>
          )}
        </div>
        <Button size="sm" variant="secondary" onClick={refresh} disabled={busy || refreshing}>
          {refreshing ? t.cleanup.refreshing : t.cleanup.rescan}
        </Button>
      </div>

      <SegmentedControl
        label={t.cleanup.cleanupWorkspace}
        value={pane}
        options={[
          { value: "findings", label: t.cleanup.findings },
          { value: "history", label: t.cleanup.historyCount(history.length) },
        ]}
        onChange={(v) => setPane(v as Pane)}
      />

      {note && (
        <Notice
          tone={note.tone === "error" ? "bad" : note.tone}
          action={pane === "findings" && history.length > 0 ? (
            <Button size="sm" variant="secondary" onClick={() => setPane("history")}>
              {t.cleanup.historyAndRestore}
            </Button>
          ) : undefined}
        >
          {note.text}
          {note.detail && <span className="ck-lines">{note.detail}</span>}
        </Notice>
      )}
      {error && (
        <Notice tone="bad">
          <span className="ck-lines">{error}</span>
        </Notice>
      )}
      {historyError && (
        <Notice tone="bad">
          <span className="ck-lines">{historyError}</span>
        </Notice>
      )}

      <div className="ck-scroll" tabIndex={0} aria-label={t.cleanup.cleanupContent}>
        {pane === "history" ? (
          historyPane
        ) : (
          <>
            {report && report.findings.some((f) => f.partial) && (
              <Notice tone="warn">{t.cleanup.partialSizes}</Notice>
            )}
            <ChromeSnapshotsLine info={report?.chrome_snapshots} />
            {byCategory.length > 0 && (
              <div className="ck-card" aria-label={t.cleanup.whereTheSpaceIs}>
                <strong>{t.cleanup.whereTheSpaceIs}</strong>
                {byCategory.map((g) => (
                  <div key={g.category} className="ck-held-row">
                    <span>
                      <strong>{g.category}</strong>
                      <span className="muted ck-reason">
                        {t.cleanup.itemCount(g.xs.length)}
                        {g.safety ? ` · ${g.safety}` : ""}
                      </span>
                    </span>
                    <span className="ck-num ck-size">{bytes(g.bytes)}</span>
                  </div>
                ))}
              </div>
            )}
            {report && eligible.length === 0 && <p className="muted ck-empty">{t.cleanup.nothingRightNow}</p>}
            {eligible.length > 0 && (
              <p className="muted">
                <Button size="sm" variant="secondary" onClick={freeUp} disabled={busy || freeable.length === 0}>
                  {t.cleanup.freeThisUp}
                </Button>{" "}
                {t.cleanup.selectsSafe}
              </p>
            )}
            {eligible.length > 0 && (
              <div className="ck-card">
                {group(t.cleanup.safeToRegenerate, safe)}
                {group(t.cleanup.review, review)}
              </div>
            )}
            {held.length > 0 && (
              <details className="ck-held">
                <summary>
                  <ChevronRight size={14} strokeWidth={1.75} aria-hidden />
                  <span>
                    <strong>{t.cleanup.notOffered(held.length)}</strong>
                    <span className="muted"> · {t.cleanup.informational}</span>
                  </span>
                </summary>
                {held.slice(0, limit("held")).map((f) => (
                  <div key={f.id} className="ck-held-row">
                    <span>
                      <strong>{f.name}</strong>
                      <span className="muted ck-reason">{f.reason}</span>
                      {f.kind && <span className="muted ck-reason">{facts(t, f)}</span>}
                    </span>
                    <span className="ck-num ck-size">{bytes(f.bytes)}</span>
                  </div>
                ))}
                {more("held", held)}
              </details>
            )}
            <details className="ck-about">
              <summary>
                <ChevronRight size={14} strokeWidth={1.75} aria-hidden />
                <span>{t.cleanup.aboutNumbers}</span>
              </summary>
              <p className="muted">{t.cleanup.aboutText(trash)}</p>
            </details>
          </>
        )}
      </div>

      {pane === "findings" && eligible.length > 0 && (
        <div className="ck-selection">
          <div>
            <strong className="ck-num">
              {t.cleanup.selectedCount(chosen.length)} · {total(t, chosen)}
            </strong>
            <span className="muted">{t.cleanup.toMoveTo(trash)}</span>
          </div>
          <Button onClick={() => setPending(chosen)} disabled={busy || chosen.length === 0}>
            {t.cleanup.moveCount(chosen.length, trash)}
          </Button>
        </div>
      )}

      {pending && (
        <ConfirmDialog
          title={t.cleanup.confirmMoveTitle(t.cleanup.itemCount(pending.length), trash)}
          description={t.cleanup.confirmMoveDescription(
            t.cleanup.itemCount(pending.length),
            total(t, pending),
            trash,
            pending.some((f) => f.upper_bound || f.partial) ? t.cleanup.estimateUpperBound : "",
          )}
          confirmLabel={t.cleanup.moveToTrash(trash)}
          onConfirm={() => move(pending)}
          onCancel={() => setPending(null)}
        />
      )}
    </div>
  );
}
