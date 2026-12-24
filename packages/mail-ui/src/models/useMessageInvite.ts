// The calendar invite inside one open message, and the user's answer to it. The host draws it.
import { useEffect, useRef, useState } from "react";
import { answerInvite, messageInvite, openExternal, type InviteResponse, type MessageInvite } from "../lib/ipc.js";
import { useAppStore } from "../store/index.js";

const OFFSET = /(Z|[+-]\d\d:\d\d)$/;

/**
 * The instant of a start or end. A local time is read in its `TZID`; null when that is missing or is
 * not a zone the platform knows. As RFC 5545 says, a repeated wall clock means its first occurrence
 * and a skipped one takes the offset from before the gap.
 */
function instantOf(value: string, zone: string): number | null {
  if (OFFSET.test(value)) return Date.parse(value);
  if (!zone) return null;
  let format: Intl.DateTimeFormat;
  try {
    format = new Intl.DateTimeFormat("en-US", {
      timeZone: zone, hourCycle: "h23", year: "numeric", month: "2-digit", day: "2-digit",
      hour: "2-digit", minute: "2-digit", second: "2-digit",
    });
  } catch {
    return null;
  }
  const wall = Date.parse(`${value}Z`);
  if (Number.isNaN(wall)) return null;
  const wallAt = (at: number) => {
    const p = Object.fromEntries(format.formatToParts(at).map((x) => [x.type, x.value]));
    return Date.parse(`${p.year}-${p.month}-${p.day}T${p.hour}:${p.minute}:${p.second}Z`);
  };
  const offsetAt = (at: number) => wallAt(at) - at;
  const before = wall - offsetAt(wall - 86_400_000);
  const after = wall - offsetAt(wall + 86_400_000);
  return wallAt(before) !== wall && wallAt(after) === wall ? after : before;
}

/** Where a new event made from the invite starts; a time in an unknown zone keeps its date at 09:00. */
function inviteStart(invite: MessageInvite): number | undefined {
  const { start, all_day: allDay, time_zone: zone } = invite;
  if (!start) return undefined;
  const at = (allDay ? null : instantOf(start, zone)) ?? Date.parse(`${start.slice(0, 10)}T09:00:00`);
  return Number.isNaN(at) ? undefined : at;
}

// Invites the reader has already read, so "Create event" needs no second fetch.
const loaded = new Map<string, MessageInvite>();
const keyOf = (accountId: string, messageId: string) => `${accountId}\n${messageId}`;

/** The start for an event made from a message, if its invite has been read. */
export function loadedInviteStart(accountId: string, messageId: string): number | undefined {
  const invite = loaded.get(keyOf(accountId, messageId));
  return invite && inviteStart(invite);
}

/** The event's time in the user's zone; a time whose zone is unknown names the sender's. */
function inviteWhen(invite: MessageInvite): string {
  const { start, end, all_day: allDay, time_zone: zone, end_time_zone: endZone } = invite;
  if (!start) return "";
  const day: Intl.DateTimeFormatOptions = { weekday: "short", day: "numeric", month: "short", year: "numeric" };
  if (allDay) {
    // The end date of an all-day event is exclusive.
    const first = new Date(`${start}T00:00:00`);
    const last = end ? new Date(`${end}T00:00:00`) : first;
    last.setDate(last.getDate() - (last > first ? 1 : 0));
    const from = first.toLocaleDateString(undefined, day);
    return last > first ? `${from} – ${last.toLocaleDateString(undefined, day)}` : `${from} (all day)`;
  }
  const startAt = instantOf(start, zone);
  const endAt = end ? instantOf(end, endZone) : null;
  // Unless both resolve, they are the sender's wall clock, shown unconverted and labelled.
  const converted = startAt !== null && (!end || endAt !== null);
  const label = (z: string) => z || "sender's local time";
  const opts: Intl.DateTimeFormatOptions = { ...day, hour: "numeric", minute: "2-digit" };
  const from = new Date(converted ? startAt : start);
  const to = end ? new Date(converted && endAt !== null ? endAt : end) : null;
  const twoZones = !converted && !!end && !OFFSET.test(end) && endZone !== zone;
  let text = from.toLocaleString(undefined, converted ? { ...opts, timeZoneName: "short" } : opts);
  if (twoZones) text += ` (${label(zone)})`;
  if (to) {
    text += ` – ${
      to.toDateString() === from.toDateString()
        ? to.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })
        : to.toLocaleString(undefined, opts)
    }`;
  }
  return converted ? text : `${text} (${label(twoZones ? endZone : zone)})`;
}

export interface InviteCardModel {
  invite: MessageInvite;
  /** The event's time, already in the reader's words. */
  when: string;
  answering: InviteResponse | null;
  /** True while an answer is in flight: the answer buttons are disabled, and `answer` ignores more. */
  busy: boolean;
  failure: string;
  answer: (response: InviteResponse) => void;
  openInCalendar: (() => void) | null;
}

/**
 * Null until the open message is known to carry an invite. Takes the message alone, or the account
 * and message as before; with no account, the open thread's account is used.
 */
export function useMessageInvite(messageId: string, open?: boolean): InviteCardModel | null;
export function useMessageInvite(accountId: string | undefined, messageId: string, open?: boolean): InviteCardModel | null;
export function useMessageInvite(...args: [string, boolean?] | [string | undefined, string, boolean?]): InviteCardModel | null {
  const [first, second, third] = args as [string | undefined, string | boolean | undefined, boolean | undefined];
  const withAccount = typeof second === "string";
  const accountArg = withAccount ? first : undefined;
  const messageId = (withAccount ? second : first) as string;
  const open = ((withAccount ? third : second) as boolean | undefined) ?? true;
  const openAccount = useAppStore((s) => s.openThread?.account_id);
  const accountId = accountArg ?? openAccount;
  const setErr = useAppStore((s) => s.setErr);
  const [state, setState] = useState<{ key: string; invite: MessageInvite } | null>(null);
  const [answering, setAnswering] = useState<InviteResponse | null>(null);
  const [failure, setFailure] = useState("");
  const key = keyOf(accountId ?? "", messageId);
  const shown = useRef(key);
  shown.current = key;

  useEffect(() => {
    if (!open || !accountId) return;
    setFailure("");
    setAnswering(null);
    messageInvite(accountId, messageId)
      .then((invite) => {
        if (invite) loaded.set(key, invite);
        if (invite && shown.current === key) setState({ key, invite });
      })
      // Most mail has no invite, so a mail that cannot be read (offline) draws nothing.
      .catch(() => {});
  }, [accountId, messageId, open, key]);

  if (!open || !accountId || state?.key !== key) return null;
  const { invite } = state;

  return {
    invite,
    when: inviteWhen(invite),
    answering,
    busy: answering !== null,
    failure,
    answer: (response: InviteResponse) => {
      if (answering) return;
      setAnswering(response);
      setFailure("");
      answerInvite(accountId, messageId, response)
        .then((next) => {
          loaded.set(key, next);
          if (shown.current === key) setState({ key, invite: next });
        })
        .catch((e) => {
          if (shown.current === key) setFailure(String(e));
        })
        .finally(() => {
          if (shown.current === key) setAnswering(null);
        });
    },
    openInCalendar: invite.html_link
      ? () => openExternal(invite.html_link).catch((e) => setErr(String(e)))
      : null,
  };
}
