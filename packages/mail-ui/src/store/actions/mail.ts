// Mail store actions: account/health refresh, thread list loading + pagination,
// opening a thread (with inline images, attachments, trust check, labels), and the
// thread mutations (star, select, bulk actions, empty/delete-forever, nav, act-on-open).
import {
  FOLDER_LABEL,
  RISKY_EXT,
  computeListSource,
  keyOf,
} from "../../lib/mail.js";
import {
  unreadCounts,
  listThreads,
  countThreads,
  loadOlder,
  markThreadRead,
  markThreadUnread,
  scanFile,
  bulkAction,
  archiveThread,
  trashThread,
  folderCount,
  appendDiag,
  deleteDrafts,
  relabel,
  snoozeThread,
  unsnoozeThread,
  type LabelChange,
  type Thread,
} from "../../lib/ipc.js";
import { actionScope, bulkLeavesScope } from "../../lib/folderActions.js";
import { appendPage, fetchNextSearchPage } from "../../lib/searchPaging.js";
import type { AppState } from "../types.js";
import type { ThreadRef } from "../../lib/ipc/mail.js";
import type { StoreGet } from "../mk.js";
import { showDialog } from "../../hooks/dialog.js";
import { openThreadAction } from "./mail/openThread.js";
import {
  refreshAction,
  refreshAfterSyncAction,
  refreshStaticSettingsAction,
} from "./mail/refresh.js";
import {
  appendSlowDiag,
  mergeThreadRows,
  nowMs,
  perfVisibility,
  SLOW_SCOPE_MS,
} from "./mail/helpers.js";
import { mailLabels } from "../../lib/host.js";

// Progress guard for "load older" pagination. `load_older` returns the count of
// messages UPSERTED (re-fetched duplicates included), so a `before:<oldest>`
// query that re-returns the same boundary rows reports count > 0 forever — which
// the infinite-scroll effect turns into an endless reload loop (the "Loading
// older…" hang at Drafts). We remember the boundaries we last fetched at, per
// scope, and stop if a fetch doesn't move them.
let lastOlderFetch: string | null = null;
let loadThreadsSeq = 0;
const PAGE_SIZE = 100;
/** The backend's largest page. */
const MAX_PAGE = 500;
// The scope the store's `threads` belong to, and whether they reach its last local row.
let loaded = { scope: "", localDone: false };
// Counts pages appended by scrolling, so a reload that started before one runs again.
let appended = 0;

/** The list query of the current view. */
function listScope(s: ReturnType<StoreGet>) {
  const label = s.activeLabel ?? FOLDER_LABEL[s.folder];
  const account = s.activeLabel
    ? s.activeAccount
    : s.folder === "all"
      ? null
      : s.activeAccount;
  const isInboxView =
    !s.activeLabel && (s.folder === "all" || s.folder === "inbox");
  const cat = isInboxView && !s.unreadOnly ? s.category : null;
  const unreadOnly = s.unreadOnly;
  const sort = s.sortMode;
  const key = [s.folder, s.activeLabel ?? "", account ?? "*", cat ?? "", unreadOnly, sort].join("|");
  return { label, account, cat, unreadOnly, sort, key };
}

const cursorOf = (t: Thread | undefined) =>
  t ? { last_message_at: t.last_message_at, account_id: t.account_id, thread_id: t.thread_id } : null;

/** True once `row` is at or past `mark` in the backend's (time, account, thread) order. */
function reached(row: Thread, mark: Thread, sort: "newest" | "oldest"): boolean {
  if (row.last_message_at !== mark.last_message_at)
    return (row.last_message_at < mark.last_message_at) === (sort === "newest");
  if (row.account_id !== mark.account_id) return row.account_id > mark.account_id;
  return row.thread_id >= mark.thread_id;
}
type MailActions = Pick<
  AppState,
  | "refresh"
  | "refreshAfterSync"
  | "refreshStaticSettings"
  | "loadThreads"
  | "loadOlderMessages"
  | "openThreadView"
  | "saveAndScan"
  | "toggleStar"
  | "toggleStarRow"
  | "toggleSelect"
  | "toggleSelectAll"
  | "runBulk"
  | "runRelabel"
  | "snoozeRows"
  | "unsnoozeRows"
  | "navTo"
  | "actOnOpen"
>;

/** Re-read the rows in view after a change. Unlike bumping reloadKey, this leaves the
 *  selection and keyboard focus alone. A search runs again. */
function reloadRows(get: StoreGet) {
  const s = get();
  if (s.query.trim()) s.setSearchRun((n) => n + 1);
  else void s.loadThreads();
}

export function mailActions(get: StoreGet): MailActions {
  return {
    refresh: () => refreshAction(get),
    refreshAfterSync: () => refreshAfterSyncAction(get),
    refreshStaticSettings: () => refreshStaticSettingsAction(get),
    loadThreads: async (grow = 0) => {
      const s = get();
      const seq = ++loadThreadsSeq;
      const started = nowMs();
      const scope = listScope(s);
      const { label, account, cat, unreadOnly, sort } = scope;
      // A reload of the same scope reads back as far as the pages already shown.
      const same = loaded.scope === scope.key;
      const shown = same ? s.threads : [];
      const mark = shown[shown.length - 1];
      const want = Math.max(PAGE_SIZE, shown.length + grow);
      const appendedBefore = appended;
      if (!same) s.setThreadTotal(null);
      s.setThreadsLoading(true);
      countThreads(account, label, cat, unreadOnly)
        .then((n) => {
          if (seq === loadThreadsSeq) s.setThreadTotal(n);
        })
        .catch(() => {});
      try {
        let rows: Thread[] = [];
        let done = false;
        while (!done && (rows.length < want || (mark && !reached(rows[rows.length - 1], mark, sort)))) {
          const limit = Math.min(MAX_PAGE, Math.max(PAGE_SIZE, want - rows.length));
          const before = cursorOf(rows[rows.length - 1]);
          const page = await listThreads(account, label, cat, { unreadOnly, sort, before, limit });
          if (seq !== loadThreadsSeq) return;
          rows = rows.concat(page);
          done = page.length < limit;
        }
        const ms = Math.round(nowMs() - started);
        if (ms >= SLOW_SCOPE_MS) {
          appendSlowDiag(
            `THREAD load_threads ms=${ms} rows=${rows.length} account=${account ?? "*"} label=${label} category=${cat ?? "-"} visibility=${perfVisibility()}`,
          );
        }
        if (appended !== appendedBefore) return get().loadThreads(grow);
        let end = Math.min(rows.length, want);
        if (mark) {
          const at = rows.findIndex((r, i) => i >= want - 1 && reached(r, mark, sort));
          end = at < 0 ? rows.length : at + 1;
        }
        loaded = { scope: scope.key, localDone: done && end === rows.length };
        if (!loaded.localDone && !s.query.trim()) s.setNoMoreOlder(false);
        s.setThreads((prev) => mergeThreadRows(prev, rows.slice(0, end)));
      } catch (e) {
        if (seq === loadThreadsSeq) s.setErr(String(e));
      } finally {
        if (seq === loadThreadsSeq) s.setThreadsLoading(false);
      }
    },
    loadOlderMessages: async (auto) => {
      const s = get();
      if (s.loadingOlder || s.noMoreOlder) return;
      if (s.query.trim()) {
        // Search results page by keyset cursor, not by the folder boundary.
        s.setLoadingOlder(true);
        try {
          const page = await fetchNextSearchPage();
          // A replaced search's page says nothing about the new one.
          if (page === "superseded") return;
          if (page) s.setResults((prev) => appendPage(prev, page.rows));
          if (!page || page.done) s.setNoMoreOlder(true);
        } catch (e) {
          s.setErr(String(e));
          s.setNoMoreOlder(true);
        } finally {
          s.setLoadingOlder(false);
        }
        return;
      }
      const scope = listScope(s);
      const { label, account, cat, unreadOnly, sort } = scope;
      // The shown rows still belong to another scope while its first page loads.
      if (loaded.scope !== scope.key) return;
      // Local rows first.
      if (!loaded.localDone) {
        s.setLoadingOlder(true);
        try {
          const before = cursorOf(s.threads[s.threads.length - 1]);
          const page = await listThreads(account, label, cat, { unreadOnly, sort, before, limit: PAGE_SIZE });
          if (loaded.scope !== scope.key) return;
          loaded.localDone = page.length < PAGE_SIZE;
          appended++;
          s.setThreads((prev) => {
            const have = new globalThis.Set(prev.map(keyOf));
            return prev.concat(page.filter((t) => !have.has(keyOf(t))));
          });
        } catch (e) {
          s.setErr(String(e));
          s.setNoMoreOlder(true);
        } finally {
          s.setLoadingOlder(false);
        }
        return;
      }
      // Oldest first ends at the newest mail, and a fetch adds rows above it, so only
      // the button asks Gmail. `=== true`: a click handler passes its event here.
      if (auto === true && sort === "oldest") return;
      // Then Gmail. Snoozes exist only on this computer.
      if (label === "SNOOZED") {
        s.setNoMoreOlder(true);
        return;
      }
      const ids = s.activeLabel
        ? s.activeAccount
          ? [s.activeAccount]
          : []
        : s.folder === "all"
          ? s.accounts.map((a) => a.id)
          : s.activeAccount
            ? [s.activeAccount]
            : [];
      if (ids.length === 0) return;
      s.setLoadingOlder(true);
      const started = nowMs();
      try {
        // Each account's own oldest local mail in the folder, whatever the view filters.
        const oldest = await Promise.all(
          ids.map(async (id) => {
            const [row] = await listThreads(id, label, null, { sort: "oldest", limit: 1 });
            return row?.last_message_at ?? Date.now();
          }),
        );
        const boundary = `${scope.key}|${oldest.join(",")}`;
        // We already fetched at these boundaries and they didn't move — the server
        // is re-returning the same messages. Stop, or we loop forever.
        if (lastOlderFetch === boundary) {
          s.setNoMoreOlder(true);
          appendDiag(`load-older: no progress (${boundary}) — halting`).catch(() => {});
          return;
        }
        const counts = await Promise.all(
          ids.map((id, i) => loadOlder(id, label, oldest[i], 50)),
        );
        const ms = Math.round(nowMs() - started);
        if (ms >= SLOW_SCOPE_MS) {
          appendSlowDiag(
            `THREAD load_older ms=${ms} counts=${counts.join(",")} scope=${scope.key} visibility=${perfVisibility()}`,
          );
        }
        lastOlderFetch = boundary;
        if (counts.reduce((a, b) => a + b, 0) === 0) s.setNoMoreOlder(true);
        else await get().loadThreads(PAGE_SIZE);
      } catch (e) {
        s.setErr(String(e));
        s.setNoMoreOlder(true);
      } finally {
        s.setLoadingOlder(false);
      }
    },
    openThreadView: (t) => openThreadAction(get, t),
    saveAndScan: async (label, download) => {
      const s = get();
      if (
        RISKY_EXT.test(label) &&
        (await showDialog({
          kind: "confirm",
          message: mailLabels().downloadRiskyConfirm(label),
        })) !== "ok"
      )
        return;
      download()
        .then((path) => {
          s.showUndo(mailLabels().downloadScanning(label), [], "");
          scanFile(path)
            .then((verdict) => {
              if (verdict === "threat")
                s.setErr(mailLabels().downloadThreat(label));
              else
                s.showUndo(
                  verdict === "clean"
                    ? mailLabels().downloadClean(label)
                    : mailLabels().downloadNotScanned(label),
                  [],
                  "",
                );
            })
            .catch(() => {});
        })
        .catch((e) => s.setErr(String(e)));
    },
    toggleStar: () => {
      const s = get();
      if (!s.openThread) return;
      const next = !s.openStarred;
      s.setOpenStarred(next);
      bulkAction(
        [
          {
            account_id: s.openThread.account_id,
            thread_id: s.openThread.thread_id,
          },
        ],
        next ? "star" : "unstar",
      ).catch((e) => s.setErr(String(e)));
    },
    toggleStarRow: (t) => {
      const s = get();
      const next = !t.starred;
      const same = (x: Thread) =>
        x.account_id === t.account_id && x.thread_id === t.thread_id;
      s.setThreads((prev) =>
        prev.map((x) => (same(x) ? { ...x, starred: next } : x)),
      );
      s.setResults((prev) =>
        prev.map((x) => (same(x) ? { ...x, starred: next } : x)),
      );
      bulkAction(
        [{ account_id: t.account_id, thread_id: t.thread_id }],
        next ? "star" : "unstar",
      ).catch((e) => s.setErr(String(e)));
    },
    toggleSelect: (t) => {
      const k = keyOf(t);
      get().setSelected((prev) => {
        const next = new globalThis.Set(prev);
        if (next.has(k)) next.delete(k);
        else next.add(k);
        return next;
      });
    },
    toggleSelectAll: () => {
      const s = get();
      const list = computeListSource(
        s.threads,
        s.results,
        s.query,
        s.unreadOnly,
        s.sortMode,
      );
      const all =
        list.length > 0 && list.every((t) => s.selected.has(keyOf(t)));
      s.setSelected(
        all ? new globalThis.Set() : new globalThis.Set(list.map(keyOf)),
      );
    },
    runBulk: async (action, refs) => {
      const s = get();
      if (refs.length === 0) return;
      // The Gmail label of the rows on screen: over a search that is not the sidebar folder.
      const acting = actionScope(s.folder, s.query, s.searchHere, s.activeLabel);
      const scope =
        s.activeLabel && (!s.query.trim() || (acting === "search" && s.searchHere))
          ? s.activeLabel
          : FOLDER_LABEL[acting === "search" ? "allmail" : acting];
      // Already in Trash: there is no further delete to do.
      if (action === "trash" && scope === "TRASH") return;
      const keys = new globalThis.Set(refs.map(keyOf));
      const patch: Partial<Thread> | null =
        action === "read" || action === "unread"
          ? { unread: action === "unread" }
          : action === "star" || action === "unstar"
            ? { starred: action === "star" }
            : null;
      if (patch) {
        const apply = (prev: Thread[]) =>
          prev.map((x) => (keys.has(keyOf(x)) ? { ...x, ...patch } : x));
        s.setThreads(apply);
        s.setResults(apply);
      }
      if (bulkLeavesScope(action, scope)) {
        const drop = (prev: Thread[]) => prev.filter((x) => !keys.has(keyOf(x)));
        s.setThreads(drop);
        // Search still finds archived and muted mail.
        if (action !== "archive" && action !== "mute") s.setResults(drop);
      }
      s.setSelected(new globalThis.Set());
      let changes: LabelChange[] = [];
      try {
        changes = await bulkAction(refs, action);
      } catch (e) {
        s.setErr(String(e));
      }
      reloadRows(get);
      unreadCounts()
        .then(s.setCounts)
        .catch(() => {});
      folderCount("DRAFT", s.activeAccount)
        .then(s.setDraftCount)
        .catch(() => {});
      if (changes.length)
        s.showUndo(mailLabels().bulkDone(action, refs.length), refs, "revert", changes);
    },
    runRelabel: async (done, groups) => {
      const s = get();
      const refs = groups.flatMap((g) => g.refs);
      if (refs.length === 0) return;
      const scope = s.activeLabel ?? FOLDER_LABEL[s.folder];
      const gone = new globalThis.Set(
        groups.filter((g) => g.remove.includes(scope)).flatMap((g) => g.refs.map(keyOf)),
      );
      const marks = new globalThis.Map<string, boolean>();
      for (const g of groups) {
        if (!g.add.includes("IMPORTANT") && !g.remove.includes("IMPORTANT")) continue;
        for (const r of g.refs) marks.set(keyOf(r), g.add.includes("IMPORTANT"));
      }
      const mark = (prev: Thread[]) =>
        prev.map((x) => {
          const important = marks.get(keyOf(x));
          return important === undefined ? x : { ...x, important };
        });
      s.setThreads((prev) => mark(prev).filter((x) => !gone.has(keyOf(x))));
      if (marks.size) s.setResults(mark);
      s.setSelected(new globalThis.Set());
      const changes: LabelChange[] = [];
      try {
        for (const g of groups) changes.push(...(await relabel(g.refs, g.add, g.remove)));
      } catch (e) {
        s.setErr(String(e));
      }
      reloadRows(get);
      unreadCounts()
        .then(s.setCounts)
        .catch(() => {});
      if (changes.length)
        s.showUndo(mailLabels().bulkDone(done, refs.length), refs, "revert", changes);
    },
    snoozeRows: async (refs, untilMs) => {
      const s = get();
      s.setListSnoozeOpen(false);
      if (refs.length === 0) return;
      const keys = new globalThis.Set(refs.map(keyOf));
      if (bulkLeavesScope("snooze", s.activeLabel ?? FOLDER_LABEL[s.folder])) {
        const drop = (prev: Thread[]) => prev.filter((x) => !keys.has(keyOf(x)));
        s.setThreads(drop);
        s.setResults(drop);
      }
      s.setSelected(new globalThis.Set());
      const snoozed: (ThreadRef & { until_ms: number | null })[] = [];
      try {
        for (const r of refs) {
          const before = await snoozeThread(r.account_id, r.thread_id, untilMs);
          snoozed.push({ ...r, until_ms: before });
        }
      } catch (e) {
        s.setErr(String(e));
      }
      reloadRows(get);
      unreadCounts()
        .then(s.setCounts)
        .catch(() => {});
      if (snoozed.length)
        s.showUndo(mailLabels().bulkDone("snooze", snoozed.length), snoozed, "unsnooze");
    },
    unsnoozeRows: async (refs) => {
      const s = get();
      if (refs.length === 0) return;
      const keys = new globalThis.Set(refs.map(keyOf));
      if (bulkLeavesScope("unsnooze", s.activeLabel ?? FOLDER_LABEL[s.folder])) {
        const drop = (prev: Thread[]) => prev.filter((x) => !keys.has(keyOf(x)));
        s.setThreads(drop);
        s.setResults(drop);
      }
      s.setSelected(new globalThis.Set());
      const woken: (ThreadRef & { until_ms: number | null })[] = [];
      try {
        for (const r of refs) {
          const before = await unsnoozeThread(r.account_id, r.thread_id);
          woken.push({ ...r, until_ms: before });
        }
      } catch (e) {
        s.setErr(String(e));
      }
      reloadRows(get);
      unreadCounts()
        .then(s.setCounts)
        .catch(() => {});
      if (woken.length)
        s.showUndo(mailLabels().bulkDone("unsnooze", woken.length), woken, "unsnooze");
    },
    navTo: (delta) => {
      const s = get();
      if (!s.openThread) return;
      const list = computeListSource(
        s.threads,
        s.results,
        s.query,
        s.unreadOnly,
        s.sortMode,
      );
      const idx = list.findIndex(
        (t) =>
          t.account_id === s.openThread!.account_id &&
          t.thread_id === s.openThread!.thread_id,
      );
      if (idx < 0) return;
      const target = list[idx + delta];
      if (target) s.openThreadView(target);
    },
    actOnOpen: (kind) => {
      const s = get();
      if (!s.openThread) return;
      // Already in Trash: moving it there again would only claim a delete that did not happen.
      if (kind === "trash" && s.openLabels.includes("TRASH")) return;
      // Gmail 1:1: drafts are deleted via `drafts.delete`, not `messages.modify
      // TRASH`. If the open thread carries the DRAFT label, trash becomes
      // discard. This catches every entry point (toolbar trash button, more
      // menu "Delete", future hotkeys) without needing per-callsite gating.
      if (kind === "trash" && s.openLabels.includes("DRAFT")) {
        const ref: ThreadRef = {
          account_id: s.openThread.account_id,
          thread_id: s.openThread.thread_id,
        };
        const advance = nextThreadAfter(s, ref);
        s.setThreads((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
        s.setResults((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
        deleteDrafts([ref])
          .then(() => {
            refreshCounts(s);
            folderCount("DRAFT", s.activeAccount)
              .then(s.setDraftCount)
              .catch(() => {});
          })
          .catch((e) => {
            // The draft is still there: report it, drop the "discarded" toast and bring the row back.
            if (get().undo?.refs[0] === ref) s.clearUndo();
            s.setErr(String(e));
            s.setReloadKey((k) => k + 1);
            s.setSearchRun((n) => n + 1);
          });
        // `drafts.delete` is permanent, so the toast offers no Undo.
        s.showUndo(mailLabels().threadDraftDiscarded, [ref], "");
        advance();
        return;
      }
      const ref: ThreadRef = {
        account_id: s.openThread.account_id,
        thread_id: s.openThread.thread_id,
      };
      actOnOpenMap[kind](get, ref);
    },
  };
}

// actOnOpen was an 86-line if/else chain over five "act on the open thread"
// actions (archive/trash/spam/unread/read). Split into one helper per kind so
// each branch's intent is local — the dispatch map at the bottom is the only
// place that decides which kind routes where. Behavior identical to the
// pre-split chain; the public `actOnOpen(kind)` signature is unchanged so the
// five existing call sites (ReaderToolbar, ReaderMoreMenu, useKeyboardShortcuts)
// need no edits.

type ActOnOpenKind = "archive" | "trash" | "spam" | "unread" | "read";
type ActOnOpenFn = (get: StoreGet, ref: ThreadRef) => void;

const sameAsRef = (ref: ThreadRef) => (x: Thread) =>
  x.account_id === ref.account_id && x.thread_id === ref.thread_id;

const refreshCounts = (s: ReturnType<StoreGet>) => {
  if (!s.query.trim()) void s.loadThreads();
  unreadCounts()
    .then(s.setCounts)
    .catch(() => {});
};

const actArchive: ActOnOpenFn = (get, ref) => {
  const s = get();
  const advance = nextThreadAfter(s, ref);
  s.setThreads((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
  s.setResults((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
  archiveThread(ref.account_id, ref.thread_id)
    .then(() => {
      refreshCounts(s);
      folderCount("DRAFT", s.activeAccount)
        .then(s.setDraftCount)
        .catch(() => {});
    })
    .catch(() => {});
  s.showUndo(mailLabels().threadArchived, [ref], "unarchive");
  advance();
};

const actTrash: ActOnOpenFn = (get, ref) => {
  const s = get();
  const advance = nextThreadAfter(s, ref);
  s.setThreads((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
  s.setResults((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
  trashThread(ref.account_id, ref.thread_id)
    .then(() => {
      refreshCounts(s);
      folderCount("DRAFT", s.activeAccount)
        .then(s.setDraftCount)
        .catch(() => {});
    })
    .catch(() => {});
  s.showUndo(mailLabels().threadTrashed, [ref], "untrash");
  advance();
};

const actSpam: ActOnOpenFn = (get, ref) => {
  const s = get();
  const advance = nextThreadAfter(s, ref);
  s.setThreads((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
  s.setResults((prev) => prev.filter((x) => !sameAsRef(ref)(x)));
  bulkAction([ref], "spam")
    .then(() => {
      refreshCounts(s);
      folderCount("DRAFT", s.activeAccount)
        .then(s.setDraftCount)
        .catch(() => {});
    })
    .catch(() => {});
  s.showUndo(mailLabels().threadSpammed, [ref], "unspam");
  advance();
};

const actRead: ActOnOpenFn = (get, ref) => {
  const s = get();
  const same = sameAsRef(ref);
  s.setThreads((prev) => prev.map((x) => (same(x) ? { ...x, unread: false } : x)));
  s.setResults((prev) => prev.map((x) => (same(x) ? { ...x, unread: false } : x)));
  markThreadRead(ref.account_id, ref.thread_id)
    .then(() => refreshCounts(s))
    .catch(() => {});
};

const actUnread: ActOnOpenFn = (get, ref) => {
  const s = get();
  const same = sameAsRef(ref);
  s.setThreads((prev) => prev.map((x) => (same(x) ? { ...x, unread: true } : x)));
  s.setResults((prev) => prev.map((x) => (same(x) ? { ...x, unread: true } : x)));
  markThreadUnread(ref.account_id, ref.thread_id)
    .then(() => refreshCounts(s))
    .catch(() => {});
  s.setOpenThread(null);
};

const actOnOpenMap: Record<ActOnOpenKind, ActOnOpenFn> = {
  archive: actArchive,
  trash: actTrash,
  spam: actSpam,
  read: actRead,
  unread: actUnread,
};

/** Look up the thread that should become active once `ref` is removed —
 *  MUST be called before the removing `setThreads`/`setResults` filter runs,
 *  since the store's `get()` reflects those synchronously and would otherwise
 *  see the already-filtered list (losing the "jump to the next thread" UX).
 *  Returns a thunk that applies the decision; callers invoke it after the
 *  filter + showUndo, matching the original inline ordering. Shared by
 *  archive/trash/spam — the three "act + advance" actions. */
function nextThreadAfter(s: ReturnType<StoreGet>, ref: ThreadRef): () => void {
  const list = computeListSource(
    s.threads,
    s.results,
    s.query,
    s.unreadOnly,
    s.sortMode,
  );
  const idx = list.findIndex(sameAsRef(ref));
  const nextThread = list[idx + 1] ?? null;
  return () => {
    if (nextThread) s.openThreadView(nextThread);
    else s.setOpenThread(null);
  };
}
