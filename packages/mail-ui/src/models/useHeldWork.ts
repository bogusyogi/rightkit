// Held work: what an older version of the app queued and never sent. Each item waits for the person to
// send it again or discard it. A host without the commands has no held work and hears nothing of it.
// The host is called only while the lock state is known and unlocked, and a lock empties the list.
import { useCallback, useEffect, useRef, useState } from "react";
import { useAppStore } from "../store/index.js";
import { showDialog } from "../hooks/dialog.js";
import {
  heldWorkDiscard,
  heldWorkList,
  heldWorkSendAgain,
  type HeldKind,
  type HeldWork,
} from "../lib/ipc/held.js";
import { appLockStatus, listLabels, type LabelRow } from "../lib/ipc.js";
import { labelChip } from "../lib/mail.js";
import { mailLabels } from "../lib/host.js";
import { isUnlocked } from "../lib/lockState.js";
import { reportFailure } from "../lib/reportFailure.js";

export interface HeldItem {
  /** Unique over both kinds. */
  key: string;
  kind: HeldKind;
  id: string;
  account: string;
  /** Null for a mail or label change, which has no recipient. */
  recipient: string | null;
  /** The recipient line as the host words it: null with no recipient field, else the address or the no-recipient wording. */
  recipientLine: string | null;
  subject: string;
  /** The original scheduled time of a message; when a change was queued. */
  when: string;
  /** What a change would do; null for a message. */
  change: string | null;
  busy: boolean;
  /** Why the last action on this item failed. */
  error: string | null;
  sendAgain(): void;
  /** Asks for confirmation first. */
  discard(): void;
}

type Status = { busy: boolean; error: string | null };

const NOTHING: HeldWork = { messages: [], changes: [] };
/** The answer of a host that has no list command, natively or in the browser mock. */
const NO_COMMAND = /(command held_work_list not (found|allowed)|no qa mock registered for ipc command: held_work_list)/i;
const keyFor = (kind: HeldKind, id: string) => `${kind}:${id}`;
/** Asked after a failure: a host that locked first refuses the call, and that is not an error. */
const hostLocked = async () => {
  const lock = await appLockStatus().catch(() => null);
  return lock !== null && !isUnlocked(lock);
};

export function useHeldWork() {
  const reloadKey = useAppStore((s) => s.reloadKey);
  const setErr = useAppStore((s) => s.setErr);
  const unlocked = useAppStore((s) => s.appLock !== null && isUnlocked(s.appLock));
  // Counts the locks seen. An answer that started before one is dropped.
  const epoch = useRef(0);
  const [work, setWork] = useState<HeldWork>(NOTHING);
  // Label ids repeat across accounts, so each account's catalogue is kept under its own id.
  const [catalogues, setCatalogues] = useState<Record<string, LabelRow[]>>({});
  const [status, setStatus] = useState<Record<string, Status>>({});
  const [open, setOpen] = useState(false);
  const latest = useRef(0);
  // Guards a second click before React has drawn the button disabled.
  const running = useRef(new Set<string>());
  // Items whose last action failed stay listed, with the error, even if a reload no longer names them.
  const failed = useRef(new Set<string>());

  // Read from the store at the moment of the call, not from the last render.
  const mayCall = (since = epoch.current) => {
    const lock = useAppStore.getState().appLock;
    return since === epoch.current && lock !== null && isUnlocked(lock);
  };

  const load = useCallback(() => {
    if (!mayCall()) return;
    const seq = ++latest.current;
    heldWorkList().then(
      (next) => {
        if (seq !== latest.current) return;
        setWork((prev) => {
          const keep = <T extends { id: string }>(kind: HeldKind, was: T[], now: T[]) => [
            ...now,
            ...was.filter((w) => failed.current.has(keyFor(kind, w.id)) && !now.some((n) => n.id === w.id)),
          ];
          return {
            messages: keep("message", prev.messages, next.messages),
            changes: keep("change", prev.changes, next.changes),
          };
        });
      },
      async (e) => {
        if (seq !== latest.current || NO_COMMAND.test(String(e))) return;
        if ((await hostLocked()) || seq !== latest.current || !mayCall()) return;
        reportFailure("held_work.list", e);
        setErr(String(e));
      },
    );
  }, [setErr]);

  useEffect(() => {
    if (unlocked) return;
    epoch.current++;
    latest.current++;
    failed.current.clear();
    setWork(NOTHING);
    setCatalogues({});
    setStatus({});
    setOpen(false);
  }, [unlocked]);

  useEffect(load, [load, reloadKey, unlocked]);

  const labelAccounts = JSON.stringify(
    [...new Set(work.changes.filter((c) => c.add_labels.length || c.rem_labels.length).map((c) => c.account_id))].sort(),
  );
  useEffect(() => {
    if (!mayCall()) return;
    const since = epoch.current;
    for (const account of JSON.parse(labelAccounts) as string[]) {
      listLabels(account).then(
        (rows) => {
          if (mayCall(since)) setCatalogues((all) => ({ ...all, [account]: rows }));
        },
        (e) => reportFailure("held_work.labels", e),
      );
    }
  }, [labelAccounts, reloadKey, unlocked]);

  /** `run` resolves false when the person backed out. */
  async function act(kind: HeldKind, id: string, run: (since: number) => Promise<boolean>) {
    const key = keyFor(kind, id);
    if (running.current.has(key) || !mayCall()) return;
    const since = epoch.current;
    running.current.add(key);
    setStatus((s) => ({ ...s, [key]: { busy: true, error: s[key]?.error ?? null } }));
    try {
      if (!(await run(since))) {
        setStatus((s) => ({ ...s, [key]: { busy: false, error: s[key]?.error ?? null } }));
        return;
      }
      failed.current.delete(key);
      latest.current++; // a list asked for before this action must not bring the item back
      setWork((w) => ({
        messages: kind === "message" ? w.messages.filter((m) => m.id !== id) : w.messages,
        changes: kind === "change" ? w.changes.filter((c) => c.id !== id) : w.changes,
      }));
      setStatus(({ [key]: _done, ...rest }) => rest);
      load();
    } catch (e) {
      if ((await hostLocked()) || !mayCall(since)) {
        setStatus(({ [key]: _locked, ...rest }) => rest);
        return;
      }
      reportFailure("held_work.action", e);
      failed.current.add(key);
      setStatus((s) => ({ ...s, [key]: { busy: false, error: String(e) } }));
    } finally {
      running.current.delete(key);
    }
  }

  function item(
    kind: HeldKind,
    id: string,
    rest: Pick<HeldItem, "account" | "recipient" | "subject" | "when" | "change">,
  ): HeldItem {
    const key = keyFor(kind, id);
    const wording = mailLabels();
    return {
      key,
      kind,
      id,
      ...rest,
      recipientLine:
        rest.recipient === null ? null : rest.recipient ? wording.heldRecipient(rest.recipient) : wording.heldNoRecipient,
      busy: status[key]?.busy ?? false,
      error: status[key]?.error ?? null,
      sendAgain: () =>
        void act(kind, id, async () => {
          await heldWorkSendAgain(kind, id);
          return true;
        }),
      discard: () =>
        void act(kind, id, async (since) => {
          const message = mailLabels().heldDiscardConfirm(rest.subject);
          if ((await showDialog({ kind: "confirm", message })) !== "ok") return false;
          // The app may have locked while the question was open.
          if (!mayCall(since)) return false;
          await heldWorkDiscard(kind, id);
          return true;
        }),
    };
  }

  const words = mailLabels();
  const time = (ms: number) => new Date(ms).toLocaleString();
  const labelName = (account: string, id: string) =>
    catalogues[account]?.find((l) => l.id === id)?.name ?? labelChip(id) ?? id;
  // Empty from the first render of a lock, before the effect above has cleared the state.
  const listed = unlocked ? work : NOTHING;
  const items: HeldItem[] = [
    ...listed.messages.map((m) =>
      item("message", m.id, {
        account: m.account_id,
        recipient: m.to,
        subject: m.subject || words.noSubject,
        when: words.heldScheduled(m.scheduled_ms === null ? null : time(m.scheduled_ms)),
        change: null,
      }),
    ),
    ...listed.changes.map((c) =>
      item("change", c.id, {
        account: c.account_id,
        recipient: null,
        subject: c.subject || words.noSubject,
        when: words.heldQueued(time(c.created_ms)),
        change: words.heldChange(
          c.op_class,
          c.add_labels.map((id) => labelName(c.account_id, id)),
          c.rem_labels.map((id) => labelName(c.account_id, id)),
        ),
      }),
    ),
  ];

  // Closed again once empty, so later work does not open the dialog by itself.
  useEffect(() => {
    if (items.length === 0) setOpen(false);
  }, [items.length]);

  return {
    messages: listed.messages.length,
    changes: listed.changes.length,
    items,
    /** The bar shows only while something is held. */
    visible: items.length > 0,
    open: open && items.length > 0,
    review: () => setOpen(true),
    close: () => setOpen(false),
  };
}
