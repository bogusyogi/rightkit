// Send/draft/schedule lifecycle, extracted from App. This machinery must outlive
// the compose drawer (the undo-send hold timer and debounced autosave fire after
// the drawer closes), so it lives here at the App level rather than in useCompose
// (which is the in-drawer form behavior). Owns the timers as refs. Nothing here may
// drop typed text: every change is written to the encrypted database (composeSession).
import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../store/index.js";
import type { ComposeState, PendingSend } from "../store/types.js";
import { mailLabels } from "../lib/host.js";
import { isUnlocked } from "../lib/lockState.js";
import { showDialog } from "./dialog.js";
import {
  discard,
  dropLocal,
  editorHasOpened,
  entryAddress,
  flushLocal,
  freeze,
  freezeSettled,
  gmailDraftIdOf,
  hasContent,
  invalidRecipient,
  onComposeEdited,
  onLocalSaveFailed,
  parseLocalDraft,
  recipientEntries,
  releaseEditor,
  saveGmail,
  saveLocal,
  settleSaves,
  snapshot,
  splitHold,
  thaw,
  toSendReq,
  track,
} from "../lib/composeSession.js";
import { recordSaved } from "../store/actions/compose.js";
import {
  type SendReq,
  sendEmail,
  scheduleSend,
  archiveThread,
  bulkAction,
  finishQuit,
  appLockStatus,
  getLocalDraft,
  listLocalDrafts,
} from "../lib/ipc.js";
import { createHeldSends } from "../lib/heldSends.js";
import { reportFailure } from "../lib/reportFailure.js";

/** The engine's refusal of a send it has not taken (`SEND_NOT_ACCEPTED` in rightkit-mail-engine). */
const SEND_NOT_ACCEPTED = "not sent: the app locked before the message was accepted";
/** Prefix of the engine's other send errors after which nothing is queued (`SEND_NOT_QUEUED`). */
const SEND_NOT_QUEUED = "not queued: ";

const LOCAL_SAVE_MS = 400;
const GMAIL_SAVE_MS = 2500;
/** Attachments and pasted images are uploaded again by every save, so they wait longer. */
const GMAIL_SAVE_HEAVY_MS = 20000;
/** How long a quit waits for Gmail saves; the shell exits by itself after 15 s. */
const QUIT_SAVE_WAIT_MS = 8000;
/** A quit waits this long for a message whose Undo time is nearly over; one due later goes after the next start. */
const QUIT_HOLD_WAIT_MS = 6000;
/** The longest Undo time the settings offer; a stored deadline further away comes from a changed clock. */
const MAX_HOLD_MS = 30_000;

/** The open compose with its body as the editor holds it. */
function current(): ComposeState | null {
  const c = useAppStore.getState().compose;
  return c ? snapshot(c) : null;
}

function request(c: ComposeState): SendReq | null {
  const s = useAppStore.getState();
  const accountId = c.accountId || s.activeAccount;
  return accountId ? toSendReq(c, accountId, s.aliases) : null;
}

/** Put a draft back among the minimised ones. */
function setAside(draft: ComposeState): void {
  useAppStore
    .getState()
    .setMinimized((all) => [...all.filter((d) => d.nonce !== draft.nonce), { ...draft, keep: true }]);
}

/** Write the open compose to the encrypted database now. */
async function keepCurrent(): Promise<void> {
  const c = current();
  // Before its editor exists nothing has been written, and there is nothing to compare with.
  if (!c || !(c.keep || editorHasOpened(c.nonce)) || !hasContent(c)) return;
  if (!c.keep) {
    useAppStore.getState().setCompose((prev) => (prev?.nonce === c.nonce ? { ...prev, keep: true } : prev));
  }
  await saveLocal(c);
}

/** Give a message that was not queued back to its writer. */
function restore(draft: ComposeState): void {
  thaw(draft.nonce);
  setAside(draft);
  void saveLocal(draft);
}

/** After a failed schedule, which writes its outbox row in one step: a local copy that is still there
 *  (or cannot be asked for) means nothing was queued. Never for a send. */
async function recoverUnscheduled(draft: ComposeState, saved: boolean): Promise<void> {
  const queuedNowhere =
    !saved ||
    (await getLocalDraft(draft.accountId, String(draft.nonce)).then(
      (text) => text !== null,
      () => true,
    ));
  if (queuedNowhere) restore(draft);
}

export function useSend() {
  const compose = useAppStore((s) => s.compose);
  const lockState = useAppStore((s) => s.appLock?.state);
  const pendingSends = useAppStore((s) => s.pendingSends);
  const setCompose = useAppStore((s) => s.setCompose);
  const openDraft = useAppStore((s) => s.openDraft);
  const minimize = useAppStore((s) => s.minimizeCompose);
  const setErr = useAppStore((s) => s.setErr);
  const setPresend = useAppStore((s) => s.setPresend);
  const setPendingSends = useAppStore((s) => s.setPendingSends);
  const setSending = useAppStore((s) => s.setSending);
  const setScheduleOpen = useAppStore((s) => s.setScheduleOpen);
  const setScheduleAt = useAppStore((s) => s.setScheduleAt);
  const setReloadKey = useAppStore((s) => s.setReloadKey);
  const showUndo = useAppStore((s) => s.showUndo);
  const appLock = useAppStore((s) => s.appLock);
  const setAppLock = useAppStore((s) => s.setAppLock);
  const unlocked = isUnlocked(appLock);

  const localTimer = useRef<number | null>(null); // local copy, at most this often
  const autosaveRef = useRef<number | null>(null); // debounced Gmail draft timer
  const inFlightSendRef = useRef<Promise<unknown>>(Promise.resolve());
  const fireSendRef = useRef<(pending: PendingSend) => Promise<void>>(async () => {});
  const autosaveNowRef = useRef<() => void>(() => {});
  const restoredRef = useRef(false);
  const quittingRef = useRef(false);
  const unconfirmedRef = useRef<ComposeState[]>([]); // failed sends that may or may not be queued

  const heldRef = useRef<ReturnType<typeof createHeldSends<PendingSend>> | null>(null);
  const held = (heldRef.current ??= createHeldSends<PendingSend>({
    idOf: (p) => p.draft.nonce,
    fire: (p) => void fireSendRef.current(p),
    onChange: setPendingSends,
  }));

  /** Take the open compose off the screen; the caller owns its content from here. */
  function takeDown() {
    if (autosaveRef.current) {
      window.clearTimeout(autosaveRef.current);
      autosaveRef.current = null;
    }
    setScheduleOpen(false);
    setScheduleAt("");
    releaseEditor();
    setCompose(null);
  }

  /** Save to Gmail Drafts and drop the local copy; a refused or offline save keeps the draft. */
  async function storeAndClose(draft: ComposeState) {
    const req = request(draft);
    const saved = saveLocal(draft);
    showUndo(mailLabels().draftSaving, [], "");
    try {
      if (!req) throw new Error("no account");
      await saveGmail(draft, req);
      await saved;
      await dropLocal(draft);
      showUndo(mailLabels().draftSaved, [], "");
      // The backend wrote the draft into the local DB, so re-querying shows
      // it in Drafts immediately — no full syncAll (which was the lag).
      setReloadKey((k) => k + 1);
    } catch (e) {
      setAside(draft);
      setErr(mailLabels().draftKeptLocally(String(e)));
    }
  }

  /** Close the compose drawer. Anything written is saved; nothing is discarded here. */
  function closeCompose() {
    const c = current();
    takeDown();
    if (!c) return;
    if (hasContent(c)) void track(storeAndClose({ ...c, keep: true }));
    else void dropLocal(c);
  }

  /** Set the open compose aside as a draft. */
  function minimizeCompose() {
    setScheduleOpen(false);
    setScheduleAt("");
    minimize();
  }

  /** The explicit Discard: asks when there is something to lose, then deletes both copies. */
  async function discardCompose() {
    const c = current();
    if (!c) return;
    if (hasContent(c) || c.gmailDraftId) {
      if ((await showDialog({ kind: "confirm", message: mailLabels().draftDiscardConfirm })) !== "ok") return;
    }
    if (useAppStore.getState().compose?.nonce === c.nonce) takeDown();
    // It may have been minimised while the question was open.
    useAppStore.getState().setMinimized((all) => all.filter((d) => d.nonce !== c.nonce));
    track(discard(c))
      .then(() => setReloadKey((k) => k + 1))
      .catch((e) => setErr(mailLabels().draftDiscardFailed(String(e))));
  }

  /** `close` = the manual button (closes the drawer + resyncs); otherwise a silent
   *  autosave that updates the same Gmail draft in place. */
  async function doSaveDraft(close: boolean) {
    const c = current();
    if (!c) return;
    if (close) {
      takeDown();
      await track(storeAndClose({ ...c, keep: true }));
      return;
    }
    if (!(c.keep || editorHasOpened(c.nonce)) || !hasContent(c)) return;
    const req = request(c);
    if (!req) return;
    await saveLocal(c);
    try {
      await recordSaved(useAppStore.getState, c.nonce, await saveGmail(c, req));
    } catch {
      /* the local copy holds the text */
    }
  }

  /** Save soon: locally within a moment, to Gmail once the writer pauses. */
  function scheduleAutosave() {
    if (localTimer.current === null) {
      localTimer.current = window.setTimeout(() => {
        localTimer.current = null;
        void keepCurrent();
      }, LOCAL_SAVE_MS);
    }
    const c = useAppStore.getState().compose;
    if (!c) return;
    const heavy = c.attachments.length > 0 || !!c.bodyHtml?.includes("data:image/");
    if (autosaveRef.current) window.clearTimeout(autosaveRef.current);
    autosaveRef.current = window.setTimeout(() => void track(doSaveDraft(false)), heavy ? GMAIL_SAVE_HEAVY_MS : GMAIL_SAVE_MS);
  }

  useEffect(() => {
    autosaveNowRef.current = scheduleAutosave;
  });
  // Every field change replaces the compose; the body reports its own changes.
  useEffect(() => {
    if (compose) autosaveNowRef.current();
  }, [compose]);
  useEffect(() => onComposeEdited(() => autosaveNowRef.current()), []);
  useEffect(() => onLocalSaveFailed((textKept) => setErr(mailLabels().draftNotStored(textKept))), []);

  // Drafts kept from an earlier run come back minimised, once the database is open.
  useEffect(() => {
    if (restoredRef.current || (lockState !== "unlocked" && lockState !== "disabled")) return;
    restoredRef.current = true;
    void (async () => {
      for (const key of await listLocalDrafts()) {
        const text = await getLocalDraft(key.account_id, key.id);
        const stored = text === null ? null : parseLocalDraft(text);
        if (!stored || useAppStore.getState().compose?.nonce === stored.nonce || held.known(stored.nonce)) continue;
        const { draft, hold } = splitHold(stored);
        if (!hold) {
          setAside(draft);
          continue;
        }
        // Sent before the app ended: it waits out the rest of its Undo time, then goes.
        const pending: PendingSend = {
          req: { ...toSendReq(draft, hold.accountId, []), from: hold.from },
          draftId: draft.gmailDraftId,
          draft,
          archiveRef: hold.archiveRef ?? null,
          archived: Promise.resolve(true),
          hold,
          saved: Promise.resolve(true),
        };
        held.hold(pending, Math.min(hold.until, Date.now() + MAX_HOLD_MS));
      }
    })().catch(() => {
      restoredRef.current = false; // locked: tried again when the lock changes
    });
  }, [lockState]);

  // A file dropped outside a drop target must not navigate the window away from the app.
  useEffect(() => {
    const block = (e: DragEvent) => {
      if (e.defaultPrevented || !e.dataTransfer?.types.includes("Files")) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "none";
    };
    window.addEventListener("dragover", block);
    window.addEventListener("drop", block);
    return () => {
      window.removeEventListener("dragover", block);
      window.removeEventListener("drop", block);
    };
  }, []);

  /** Build a SendReq from the current compose (null if not ready). */
  function currentSendReq(): SendReq | null {
    const c = current();
    return c ? request(c) : null;
  }

  /** Say what is wrong with the recipients; true when the message can go. */
  function recipientsOk(req: SendReq): boolean {
    for (const list of [req.to, req.cc, req.bcc]) {
      const bad = invalidRecipient(list);
      if (bad) {
        setErr(mailLabels().sendInvalidRecipient(bad));
        return false;
      }
    }
    return true;
  }

  /** Schedule the current compose to send at `whenMs`. Fires while the app runs. */
  function scheduleCompose(whenMs: number) {
    const c = current();
    const req = c && request(c);
    if (!c || !req) return;
    if (!req.to.trim()) {
      setErr(mailLabels().scheduleNeedsRecipient);
      return;
    }
    if (!recipientsOk(req)) return;
    if (whenMs <= Date.now()) {
      setErr(mailLabels().scheduleNeedsFutureTime);
      return;
    }
    const draft = { ...c, keep: true };
    takeDown();
    void (async () => {
      const saved = await saveLocal(draft);
      freeze(draft.nonce);
      try {
        await scheduleSend(req, whenMs, {
          localDraftId: String(draft.nonce),
          gmailDraftId: await gmailDraftIdOf(draft).catch(() => draft.gmailDraftId),
        });
        showUndo(mailLabels().sendScheduled, [], "");
      } catch (e) {
        await recoverUnscheduled(draft, saved);
        setErr(String(e));
      }
    })();
  }

  /** Gmail-style pre-send warnings: no subject, "attached" with no file, a large
   *  recipient set, or external recipients on a custom-domain account. */
  function presendWarnings(req: SendReq): string[] {
    const w: string[] = [];
    const labels = mailLabels();
    if (!req.subject.trim()) w.push(labels.sendWarnNoSubject);
    const bodyText = (req.isHtml ? req.body.replace(/<[^>]+>/g, " ") : req.body).toLowerCase();
    if (/\battach(ed|ment|ments|ing)?\b/.test(bodyText) && (req.attachments?.length ?? 0) === 0)
      w.push(labels.sendWarnNoAttachment);
    const recips = [req.to, req.cc, req.bcc].flatMap(recipientEntries).map(entryAddress);
    if (recips.length > 8) w.push(labels.sendWarnManyRecipients(recips.length));
    const dom = req.accountId.split("@")[1]?.toLowerCase();
    if (dom && dom !== "gmail.com" && dom !== "googlemail.com") {
      const ext = recips.filter((r) => {
        const d = r.split("@")[1]?.toLowerCase();
        return d && d !== dom;
      });
      if (ext.length) w.push(labels.sendWarnExternal(dom, ext.length));
    }
    return w;
  }

  /** Validate + (if clean) dispatch a send. `archive` = Send & Archive (the reply
   *  thread is archived). Trips the pre-send confirm if any warning fires. */
  function beginSend(archive: boolean) {
    const c = current();
    if (!c) return;
    if (!c.to.trim()) {
      setErr(mailLabels().sendNeedsRecipient);
      return;
    }
    const req = request(c);
    if (!req || !recipientsOk(req)) return;
    const draftId = c.gmailDraftId;
    const archiveRef =
      archive && c.threadId ? { account_id: c.accountId, thread_id: c.threadId } : null;
    const warnings = presendWarnings(req);
    if (warnings.length) {
      setPresend({ req, draftId, archiveRef, warnings, draft: c });
      return;
    }
    dispatchSend(req, draftId, archiveRef);
  }

  function holdMs(): number {
    return Math.max(0, useAppStore.getState().undoDelay) * 1000;
  }

  /** `of` is the compose the request was built from, when another one may be open by now. */
  function dispatchSend(
    req: SendReq,
    draftId: string | null,
    archiveRef: { account_id: string; thread_id: string } | null,
    of?: ComposeState
  ) {
    const open = current();
    const onScreen = !of || open?.nonce === of.nonce;
    const c = onScreen
      ? open
      : (useAppStore.getState().minimized.find((d) => d.nonce === of.nonce) ?? of);
    if (!c) return;
    const draft = { ...c, keep: true, gmailDraftId: c.gmailDraftId ?? draftId };
    // Archive the replied-to thread up front (independent of the send) so the
    // list updates immediately and there's no race with the post-send resync.
    const archived = archiveRef
      ? archiveThread(archiveRef.account_id, archiveRef.thread_id).then(
          () => true,
          () => false,
        )
      : Promise.resolve(false);
    if (onScreen) takeDown();
    else useAppStore.getState().setMinimized((all) => all.filter((d) => d.nonce !== c.nonce));
    // Hold the send behind an Undo toast for the configured delay (default 5s).
    // The deadline is stored now: a locked database takes no more writes, and the app may be quit while locked.
    const hold = { until: Date.now() + holdMs(), accountId: req.accountId, from: req.from, archiveRef };
    const pending: PendingSend = { req, draftId, draft, archiveRef, archived, hold, saved: saveLocal({ ...draft, hold }) };
    held.hold(pending, hold.until);
  }

  function sendCompose() {
    beginSend(false);
  }

  function sendComposeArchive() {
    beginSend(true);
  }

  /** After a send that failed without saying whether it was queued. Queuing removes the local copy, so
   *  only a copy that can be read proves it was not. Until it can be asked for, the draft stays frozen
   *  and off the screen. */
  async function restoreIfKept(draft: ComposeState): Promise<void> {
    try {
      if ((await getLocalDraft(draft.accountId, String(draft.nonce))) !== null) restore(draft);
    } catch (readError) {
      unconfirmedRef.current.push(draft);
      reportFailure("app.send-check", readError);
      try {
        setAppLock(await appLockStatus()); // so that a missed lock event still ends in a retry
      } catch (statusError) {
        reportFailure("app.lock-status", statusError);
      }
    }
  }

  useEffect(() => {
    if (!unlocked) return;
    for (const draft of unconfirmedRef.current.splice(0)) void restoreIfKept(draft);
  }, [unlocked]);

  /** Dispatch a held send once the undo window elapses. */
  async function fireSend(pending: PendingSend) {
    const { req, draft } = pending;
    setSending(true);
    let holdAgain = false;
    const work = (async () => {
      await pending.saved;
      // A write that landed after the engine took the message would bring its held copy back.
      await freezeSettled(draft.nonce);
      try {
        await sendEmail(req, {
          localDraftId: String(draft.nonce),
          gmailDraftId: await gmailDraftIdOf(draft).catch(() => draft.gmailDraftId),
        });
      } catch (e) {
        // Turned away by the app lock, it is held again below and its draft stays with it.
        const error = String(e);
        const notQueued = error.startsWith(SEND_NOT_QUEUED);
        holdAgain = error === SEND_NOT_ACCEPTED;
        if (holdAgain) thaw(draft.nonce);
        else if (notQueued) restore(draft);
        else await restoreIfKept(draft);
        throw notQueued ? error.slice(SEND_NOT_QUEUED.length) : e;
      }
      showUndo(mailLabels().sendDone, [], "");
      // The backend mirrors the sent message locally (fetch_metadata_batch +
      // apply_search_messages, compose_assets.rs) before send_email resolves, so
      // re-querying local data is enough — no full syncAll (which was the lag).
      setReloadKey((k) => k + 1);
    })();
    inFlightSendRef.current = Promise.allSettled([inFlightSendRef.current, work]);
    try {
      await work;
    } catch (e) {
      if (holdAgain) {
        // The only copy is here: hold it again until the app is unlocked. The lock is read first,
        // so a missed lock event cannot send it straight back into the refusal.
        try {
          setAppLock(await appLockStatus());
        } catch (statusError) {
          reportFailure("app.lock-status", statusError);
        }
        held.hold(pending, null);
      } else {
        setErr(String(e));
      }
    } finally {
      setSending(false);
    }
  }

  useEffect(() => {
    fireSendRef.current = fireSend;
  });

  // After unlock a refused send gets its undo window again, then goes.
  useEffect(() => {
    if (!unlocked) return;
    for (const p of held.waiting()) {
      const hold = { ...p.hold, until: Date.now() + holdMs() };
      held.hold({ ...p, hold, saved: saveLocal({ ...p.draft, hold }) }, hold.until);
    }
  }, [unlocked, pendingSends]);

  useEffect(() => {
    let active = true;
    // The shell's quit gate emits this instead of exiting (tray Quit, Cmd+Q, last window).
    listen("rightkit-shell://quit-requested", async () => {
      if (!active || quittingRef.current) return;
      quittingRef.current = true;
      await keepCurrent().catch(() => {});
      await Promise.all(useAppStore.getState().minimized.map(saveLocal));
      await flushLocal();
      // A Gmail save under way records its draft id locally, or a second draft is made later.
      // No message goes before its Undo time is over; one due later is stored and goes after the next start.
      await Promise.all([settleSaves(QUIT_SAVE_WAIT_MS), held.settle(QUIT_HOLD_WAIT_MS)]);
      for (const p of useAppStore.getState().pendingSends) void saveLocal({ ...p.draft, hold: p.hold });
      await flushLocal();
      // A send failure is already surfaced and persisted in the outbox or the local drafts.
      await inFlightSendRef.current;
      await finishQuit();
    }).catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  /** Cancel a held send and reopen the compose with its content restored; the newest when no `nonce` is given. */
  function undoSend(nonce?: number) {
    // Locked, the stored copy could not be changed, and the message would still go after the next start.
    if (!isUnlocked(useAppStore.getState().appLock)) return;
    const taken = held.take(nonce);
    if (!taken) return;
    openDraft(taken.draft);
    void saveLocal(taken.draft); // the stored copy must not go out any more
    // Undo of Send & Archive also brings the conversation back.
    const ref = taken.archiveRef;
    if (ref) {
      taken.archived
        .then(async (done) => {
          if (!done) return;
          await bulkAction([ref], "unarchive");
          setReloadKey((k) => k + 1);
        })
        .catch((e) => setErr(String(e)));
    }
  }

  return {
    closeCompose,
    minimizeCompose,
    discardCompose,
    doSaveDraft,
    scheduleAutosave,
    currentSendReq,
    scheduleCompose,
    beginSend,
    dispatchSend,
    sendCompose,
    sendComposeArchive,
    undoSend,
  };
}
