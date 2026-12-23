// What sits over the mail window: the thread and label context menus, the check before sending, the
// original-message viewer, the send and undo toasts, and the build line.
import { useEffect, useRef, useState } from "react";
import { defaultToastBus } from "@rightkit/react-shell";
import { LABEL_COLORS } from "../lib/mail.js";
import { buildInfo, type BuildInfo, type SendReq, type ThreadRef } from "../lib/ipc.js";
import { useAppStore, UNDO_TOAST_MS } from "../store/index.js";
import type { ComposeState } from "../store/types.js";
import { useLabelActions } from "../hooks/useLabelActions.js";
import { mailLabels } from "../lib/host.js";
import { isUnlocked } from "../lib/lockState.js";
import { undoLastAction } from "./mailActions.js";

export interface MailMenuItem {
  id: "open" | "archive" | "read" | "star" | "spam" | "trash" | "rename" | "hide" | "color" | "delete";
  /** Unique within the menu. */
  key: string;
  /** read: the thread is unread. star: it is starred. */
  on?: boolean;
  /** The label colour a "color" item sets, and its position in the list. */
  color?: { bg: string; text: string; index: number };
  danger?: boolean;
  separatorBefore?: boolean;
  run: () => void;
}

export interface MailContextMenuOptions {
  openLabel?: (id: string) => void;
  renameLabelUi?: (id: string) => void;
  deleteLabelUi?: (id: string) => void;
  setLabelColorUi?: (id: string, bg: string, text: string) => void;
}

/** Null while no context menu is asked for, or it would be empty. */
export function useMailContextMenu(options: MailContextMenuOptions = {}) {
  const ctx = useAppStore((s) => s.ctx);
  const setCtx = useAppStore((s) => s.setCtx);
  const openThreadView = useAppStore((s) => s.openThreadView);
  const toggleStarRow = useAppStore((s) => s.toggleStarRow);
  const runBulk = useAppStore((s) => s.runBulk);
  const toggleLabelHidden = useAppStore((s) => s.toggleLabelHidden);
  const own = useLabelActions();
  if (!ctx) return null;

  const items: MailMenuItem[] = [];
  const add = (id: MailMenuItem["id"], run: () => void, extra: Partial<MailMenuItem> = {}) =>
    items.push({ id, key: id, run, ...extra });
  const thread = ctx.t;
  const labelId = ctx.labelId;

  if (ctx.kind === "thread" && thread) {
    const ref: ThreadRef[] = [{ account_id: thread.account_id, thread_id: thread.thread_id }];
    add("open", () => openThreadView(thread));
    add("archive", () => runBulk("archive", ref));
    add("read", () => runBulk(thread.unread ? "read" : "unread", ref), { on: thread.unread });
    add("star", () => toggleStarRow(thread), { on: thread.starred });
    add("spam", () => runBulk("spam", ref));
    add("trash", () => runBulk("trash", ref), { danger: true });
  } else if (ctx.kind === "label" && labelId) {
    add("open", () => (options.openLabel ?? own.openLabel)(labelId));
    add("rename", () => (options.renameLabelUi ?? own.renameLabelUi)(labelId));
    add("hide", () => toggleLabelHidden(labelId));
    LABEL_COLORS.forEach((col, index) =>
      add("color", () => (options.setLabelColorUi ?? own.setLabelColorUi)(labelId, col.bg, col.text), {
        key: `color-${index}`,
        color: { bg: col.bg, text: col.text, index },
        separatorBefore: index === 0,
      }),
    );
    add("delete", () => (options.deleteLabelUi ?? own.deleteLabelUi)(labelId), { danger: true, separatorBefore: true });
  }

  if (items.length === 0) return null;
  return { kind: ctx.kind, x: ctx.x, y: ctx.y, items, close: () => setCtx(null) };
}

/** Set while a send is waiting on its warnings. `dispatchSend` is useSend's. */
export function usePresendCheck(
  dispatchSend: (
    req: SendReq,
    draftId: string | null,
    archiveRef: ThreadRef | null,
    draft?: ComposeState,
  ) => void,
) {
  const presend = useAppStore((s) => s.presend);
  const setPresend = useAppStore((s) => s.setPresend);
  if (!presend) return null;
  return {
    warnings: presend.warnings,
    sendAnyway() {
      const p = presend;
      setPresend(null);
      dispatchSend(p.req, p.draftId, p.archiveRef, p.draft);
    },
    keepEditing: () => setPresend(null),
  };
}

/** Set while the original source of a message is shown. */
export function useOriginalMessage() {
  const text = useAppStore((s) => s.rawView);
  const setRawView = useAppStore((s) => s.setRawView);
  return text === null ? null : { text, close: () => setRawView(null) };
}

/** A lasting toast with Undo for each held send, not shown over the lock screen, and the timed one for other undoable actions.
 *  They go to the shared toast bus; the host mounts its viewport. */
export function useSendToasts({ undoSend, doUndo = undoLastAction }: { undoSend: (nonce?: number) => void; doUndo?: () => void }) {
  const pendingSends = useAppStore((s) => s.pendingSends);
  const unlocked = useAppStore((s) => isUnlocked(s.appLock));
  const undo = useAppStore((s) => s.undo);
  const undoSendRef = useRef(undoSend);
  const doUndoRef = useRef(doUndo);
  undoSendRef.current = undoSend;
  doUndoRef.current = doUndo;
  const sending = pendingSends.length > 0;
  const shown = sending ? null : undo;

  useEffect(() => {
    if (!unlocked) return;
    const ids = pendingSends.map(({ draft }) => {
      const { sendPending, undo: label } = mailLabels();
      // Several look alike, so each then says which message it is.
      const text = pendingSends.length > 1 && draft.subject ? `${sendPending} ${draft.subject}` : sendPending;
      return defaultToastBus.push(text, { ttl: 0, action: { label, run: () => undoSendRef.current(draft.nonce) } });
    });
    return () => ids.forEach((id) => defaultToastBus.dismiss(id));
  }, [pendingSends, unlocked]);

  useEffect(() => {
    if (!shown) return;
    const id = defaultToastBus.push(shown.msg, {
      ttl: UNDO_TOAST_MS,
      action: shown.action ? { label: mailLabels().undo, run: () => doUndoRef.current() } : undefined,
    });
    return () => defaultToastBus.dismiss(id);
  }, [shown]);
}

/** The build's version, channel, commit and date; null until known or when it cannot be read. */
export function useBuildInfo(): { info: BuildInfo; date: string } | null {
  const [info, setInfo] = useState<BuildInfo | null>(null);
  useEffect(() => {
    let cancelled = false;
    void buildInfo()
      .then((b) => {
        if (!cancelled) setInfo(b);
      })
      .catch(() => {
        if (!cancelled) setInfo(null);
      });
    return () => {
      cancelled = true;
    };
  }, []);
  return info && { info, date: info.build_time.split("T")[0] ?? "" };
}
