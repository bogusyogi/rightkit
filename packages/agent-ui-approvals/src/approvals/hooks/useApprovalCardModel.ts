// Behaviour of one approval request, without markup. Nothing is approved unless the app calls
// `approve`, and `approve` acts only on the content loaded for the request on screen. Text written by
// an agent or a sender leaves this hook with its hidden characters made visible; draw it as plain text.
// Attach `denyRef`, `okRef` and `onKeyDown` as described on the model: they keep Enter off Approve.

import { useEffect, useRef, useState } from "react";
import type { KeyboardEvent, RefObject } from "react";
import {
  agentApprovalApprove,
  agentApprovalCard,
  agentApprovalDeny,
  type ApprovalCard,
  type ApprovalDecision,
} from "@rightkit/mail-ui/lib/ipc";
import type { ApprovalKind } from "@rightkit/mail-ui/lib/ipc/agentApprovals";
import { bodyStats, displayBody, visibleText } from "@rightkit/mail-ui/lib/visibleText";
import { formatBytes } from "@rightkit/settings-ui/core";
import {
  approvalKind,
  approvalLabels,
  approvalOutcome,
  approvalThreadModel,
  formatCountdown,
  secondsLeft,
  type ApprovalLabels,
} from "../lib/approvalQueue.js";
import type { useAgentApprovals } from "./useAgentApprovals.js";

export type ApprovalContent =
  | {
      type: "attach";
      path: string;
      /** The exact size the Approve click binds to, digits grouped. */
      bytes: string;
      size: string;
    }
  | ({ type: "thread" } & ReturnType<typeof approvalThreadModel>)
  | {
      type: "message";
      editedSinceCreated: boolean;
      /** Empty when the draft names none. */
      replyTo: string;
      /** Only the lists that have someone in them. */
      recipients: { field: "to" | "cc" | "bcc"; addresses: string[] }[];
      subject: string;
      attachments: string[];
      htmlOnly: boolean;
      stats: { chars: number; lines: number };
      body: string;
      /** Set when the formatted part reads differently from `body`; show it too. */
      formattedBody: string | null;
    };

export interface ApprovalRequestModel {
  id: string;
  kind: ApprovalKind;
  action: string;
  agentName: string;
  requestSentence: string;
  account: string;
  /** Empty when nothing else is waiting. */
  position: string;
  countdown: string;
  nothingUnlessApproved: string;
  /** Text to show while the content is fetched; null once it arrived or failed. */
  loading: string | null;
  loadError: string | null;
  /** Null until there is something to read. */
  content: ApprovalContent | null;
  /** The line that goes with `content`, when this kind has one. */
  notice: string | null;
  busy: boolean;
  canDeny: boolean;
  canApprove: boolean;
  denyAriaLabel: string;
  approveAriaLabel: string;
  /** Does nothing while `canDeny` is false. */
  deny: () => void;
  /** Does nothing while `canApprove` is false. Call it only from the Approve button. */
  approve: () => void;
}

/**
 * How the dialog must be opened: it moves focus nowhere itself (`denyRef` takes it) and a click
 * outside it does nothing.
 */
export const APPROVAL_DIALOG = { autoFocus: false, dismissOnBackdrop: false } as const;

export interface ApprovalCardModel {
  /** Pass both to the dialog. */
  dialog: typeof APPROVAL_DIALOG;
  /** Key the dialog with this, so every request and every result notice is drawn afresh. */
  dialogKey: string | undefined;
  /** Shown instead of the request until dismissed. */
  result: { message: string; dismiss: () => void } | null;
  /** Null while `result` is shown, and when the asked-for request is not waiting. */
  request: ApprovalRequestModel | null;
  /** Put on the button that dismisses `result`: focus moves to it. */
  okRef: RefObject<HTMLButtonElement | null>;
  /** Put on the Deny button: focus starts there for every request. */
  denyRef: RefObject<HTMLButtonElement | null>;
  /** Put on the dialog body: Enter does nothing unless a button has focus. */
  onKeyDown: (e: KeyboardEvent<HTMLElement>) => void;
  /** Esc and closing the dialog: dismisses the notice, else denies. Never approves. */
  onEscape: () => void;
}

export interface ApprovalCardModelOptions {
  /** What `useAgentApprovals` returned. */
  approvals: ReturnType<typeof useAgentApprovals>;
  labels?: Partial<ApprovalLabels>;
}

function errorText(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/**
 * The model of request `id`; `useQueuedApprovalCardModel` picks the next one itself. Keep the caller mounted
 * while the queue is empty, or a result notice is lost with it, but only while the app is unlocked:
 * unmounting it is what clears a notice when the app locks.
 */
export function useApprovalCardModel(id: string | undefined, o: ApprovalCardModelOptions): ApprovalCardModel {
  const { queue, now, refresh, dispatch } = o.approvals;
  const labels = approvalLabels(o.labels);
  const index = queue.findIndex((a) => a.id === id);
  const current = index < 0 ? undefined : queue[index];
  const denyRef = useRef<HTMLButtonElement>(null);
  const okRef = useRef<HTMLButtonElement>(null);
  const inFlight = useRef(false);
  const [loaded, setCard] = useState<ApprovalCard | null>(null);
  const [failure, setLoadErr] = useState<{ id: string; message: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<string | null>(null);
  const currentId = current?.id;
  // The effect below clears these only after a render, so take them only when they are this request's.
  const card = loaded && loaded.id === currentId ? loaded : null;
  const loadErr = failure && failure.id === currentId ? failure.message : null;

  // Fetch the content by id each time a different approval comes to the front.
  useEffect(() => {
    setCard(null);
    setLoadErr(null);
    if (!currentId) return;
    let live = true;
    agentApprovalCard(currentId)
      .then((c) => live && setCard(c))
      .catch((e) => live && setLoadErr({ id: currentId, message: errorText(e) }));
    return () => {
      live = false;
    };
  }, [currentId]);

  // An unknown kind has nothing to read first.
  const canDeny = !busy && current !== undefined && (approvalKind(current.kind) === null || card !== null || Boolean(loadErr));
  // Focus starts on Deny once it is enabled (and on OK for a result notice).
  useEffect(() => {
    (result ? okRef : denyRef).current?.focus();
  }, [currentId, result, canDeny]);

  const left = current ? secondsLeft(current.expires_at, now) : 0;
  const finish = async (decided: string, d: ApprovalDecision) => {
    dispatch({ type: "decided", id: decided });
    const msg = approvalOutcome(d, current?.kind ?? "send", labels);
    if (msg) setResult(msg);
    await refresh();
  };
  const run = async (act: () => Promise<ApprovalDecision>, decided: string) => {
    // `busy` is the rendered value; the ref also stops a second call made before the next render.
    if (busy || inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    try {
      await finish(decided, await act());
    } catch (e) {
      setResult(errorText(e));
      await refresh();
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  // Never let a stray Enter reach Approve.
  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key === "Enter" && !(e.target instanceof HTMLButtonElement)) e.preventDefault();
  };

  // Esc is the safe answer: it dismisses the result notice, or denies the request
  // (nothing happens unless the user approves). It never approves.
  const onEscape = () => {
    if (result) return setResult(null);
    if (current && !busy) void run(() => agentApprovalDeny(current.id), current.id);
  };

  let request: ApprovalRequestModel | null = null;
  if (!result && current) {
    // Approve acts only on the card loaded for this very item, and only for a known kind.
    const kind = approvalKind(current.kind);
    const isDelete = current.kind === "delete";
    const isAttach = current.kind === "attach";
    // A move to Trash needs the conversation on the card; a delete card has no hash.
    const canApprove =
      kind !== null &&
      card !== null &&
      (!isDelete || Boolean(card?.thread)) &&
      (!isAttach || Boolean(card?.attach)) &&
      left > 0 &&
      !busy;

    let content: ApprovalContent | null = null;
    if (card && kind && isAttach) {
      if (card.attach) {
        content = {
          type: "attach",
          path: visibleText(card.attach.path),
          bytes: card.attach.size.toLocaleString("en-US"),
          size: formatBytes(card.attach.size),
        };
      }
    } else if (card && kind && isDelete) {
      if (card.thread) content = { type: "thread", ...approvalThreadModel(card.thread, labels) };
    } else if (card && kind) {
      content = {
        type: "message",
        editedSinceCreated: card.edited_since_created,
        replyTo: card.reply_to ? visibleText(card.reply_to) : "",
        recipients: (["to", "cc", "bcc"] as const)
          .filter((field) => card[field].length > 0)
          .map((field) => ({ field, addresses: card[field].map(visibleText) })),
        subject: visibleText(card.subject),
        attachments: card.attachments.map((a) =>
          visibleText(
            labels.attachmentLine(
              a.name || labels.unnamedAttachment,
              a.mime_type || labels.unknownType,
              formatBytes(a.size),
            ),
          ),
        ),
        htmlOnly: card.html_only,
        stats: bodyStats(card.body),
        body: displayBody(card.body),
        formattedBody: card.html_differs ? displayBody(card.html_text) : null,
      };
    }

    request = {
      id: current.id,
      kind: current.kind,
      action: kind ? labels.action[kind] : labels.unknown.action,
      agentName: visibleText(current.agent_name) || labels.unnamedAgent,
      requestSentence: kind ? labels.request[kind] : labels.unknown.request,
      account: visibleText(current.account),
      position: labels.queuePosition(index + 1, queue.length),
      countdown: formatCountdown(left),
      nothingUnlessApproved: kind ? labels.nothingUnlessApproved[kind] : labels.unknown.nothingUnlessApproved,
      loading: kind && !card && !loadErr ? labels.loading[kind] : null,
      loadError: loadErr,
      content,
      notice: kind && content ? labels.notice[kind] : null,
      busy,
      canDeny,
      canApprove,
      denyAriaLabel: (kind ? labels.denyAriaLabel[kind] : labels.unknown.denyAriaLabel)(
        visibleText(current.agent_name),
      ),
      approveAriaLabel: kind
        ? labels.approveAriaLabel[kind](visibleText(current.account))
        : labels.unknown.approveAriaLabel,
      deny: () => {
        if (canDeny) void run(() => agentApprovalDeny(current.id), current.id);
      },
      approve: () => {
        if (canApprove && card) void run(() => agentApprovalApprove(current.id, card.content_hash), current.id);
      },
    };
  }

  return {
    dialog: APPROVAL_DIALOG,
    dialogKey: result ? "result" : current?.id,
    result: result ? { message: result, dismiss: () => setResult(null) } : null,
    request,
    okRef,
    denyRef,
    onKeyDown,
    onEscape,
  };
}

/**
 * The model of the request to show now: the oldest one waiting. Mount it as `useApprovalCardModel` says.
 */
export function useQueuedApprovalCardModel(o: ApprovalCardModelOptions): ApprovalCardModel {
  return useApprovalCardModel(o.approvals.queue[0]?.id, o);
}
