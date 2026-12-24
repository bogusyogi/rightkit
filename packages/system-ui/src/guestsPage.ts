// The guest-link logic: the guest list, read and polled; making a link behind the owner's proof, with its lease, the PIN
// gate and the countdown; cancelling it; approving a guest that joined; revoking one; and stopping them all. The host owns
// the commands, the owner proof, its card and every word; the page that draws these lives in the host.
import { useEffect, useRef, useState } from "react";
import { formatCountdown } from "@rightkit/platform-ui/countdown";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "./visible.js";
import type { DevicesRun, JoinCreated, OwnerProof } from "./devicesPage.js";

export interface GuestRecord {
  deviceId: string;
  name: string;
  status: "pending" | "approved" | "lapsed";
  checkCode: string;
  reportedSession: string | null;
  approvedAtMs: number | null;
  leaseExpiresAtMs: number;
  lastSeenMs: number | null;
  platform?: string;
  mintedBy?: string;
  refused?: string[];
}

export interface GuestLink extends JoinCreated {
  linux?: Record<string, { url?: string; size: number; sha256: string; glibc: string; command: string }>;
  linuxUnavailable?: string;
}

export interface GuestsClient {
  guests(): Promise<{ guests: GuestRecord[] }>;
  guestCreate(leaseMs: number, pin?: string, proof?: OwnerProof): Promise<GuestLink>;
  guestApprove(deviceId: string): Promise<unknown>;
  guestStopAll(): Promise<unknown>;
  joinCancel(): Promise<unknown>;
  revoke(deviceId: string): Promise<unknown>;
  /** The host's answer: `{ set: boolean }`. */
  pinStatus(): Promise<unknown>;
  pinSet(pin: string): Promise<unknown>;
}

export interface GuestsOwner {
  platformProof: boolean;
  /** The proof for a guest link of this lease, enrolling with `pin` when given; or the sentence saying why not. */
  proof(leaseMs: number, pin?: string): Promise<OwnerProof | string>;
  problem(error: unknown): string | null;
}

export interface GuestsLabels {
  approvedAt: (time: string) => string;
  code: (check: string) => string;
  lastSeen: (time: string) => string;
  learnedAt: (time: string) => string;
  leaseEightHours: string;
  leaseEnds: (time: string) => string;
  leaseOneDay: string;
  leaseSevenDays: string;
  mintedApproved: string;
  notSeenYet: string;
  reportsItself: (session: string) => string;
}

const POLL_MS = 3000;

const when = (ms: number, locale: string | undefined): string =>
  new Date(ms).toLocaleString(locale, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });

/** The time left until `ms` from `now`, as `formatCountdown` words it. */
export function countdown(ms: number, now: number): string {
  return formatCountdown(Math.round((ms - now) / 1000));
}

/** The lease choices, each with its words and its length in milliseconds; a day is the first default. */
export function leaseChoices(t: GuestsLabels): { label: string; ms: number }[] {
  return [
    { label: t.leaseEightHours, ms: 8 * 60 * 60 * 1000 },
    { label: t.leaseOneDay, ms: 24 * 60 * 60 * 1000 },
    { label: t.leaseSevenDays, ms: 7 * 24 * 60 * 60 * 1000 },
  ];
}

/** The line under a guest: the code or the introduction, the session, the approval, the lease end and the last seen. */
export function describeGuest(g: GuestRecord, t: GuestsLabels, locale: string | undefined): string {
  const introduced = g.checkCode === "";
  const parts = introduced ? [t.mintedApproved] : [t.code(g.checkCode)];
  if (g.reportedSession) parts.push(t.reportsItself(g.reportedSession));
  if (g.approvedAtMs != null) parts.push(introduced ? t.learnedAt(when(g.approvedAtMs, locale)) : t.approvedAt(when(g.approvedAtMs, locale)));
  parts.push(t.leaseEnds(when(g.leaseExpiresAtMs, locale)));
  parts.push(g.lastSeenMs != null ? t.lastSeen(when(g.lastSeenMs, locale)) : t.notSeenYet);
  return parts.join(" · ");
}

/** Where a guest stands: let in, waiting for the owner's approval, or past its lease. */
export const guestStanding = (g: Pick<GuestRecord, "status">): "active" | "waiting" | "lapsed" =>
  g.status === "approved" ? "active" : g.status === "pending" ? "waiting" : "lapsed";

/** There is something to stop while a guest is listed or a link is out. */
export const canStopAll = (guests: readonly GuestRecord[] | null, link: GuestLink | null): boolean =>
  (guests?.length ?? 0) > 0 || link !== null;

export interface GuestsPageOptions {
  client: GuestsClient;
  owner: GuestsOwner;
  labels: GuestsLabels;
  /** The page's run: the command and the reload after it. */
  run: DevicesRun;
}

/** The guest-link page's state and actions. The page draws the PIN card, the link, the list and the dialogs. */
export function useGuests({ client, owner, labels: t, run }: GuestsPageOptions) {
  const LEASE = leaseChoices(t);
  const [guests, setGuests] = useState<GuestRecord[] | null>(null);
  const [link, setLink] = useState<GuestLink | null>(null);
  const [lease, setLease] = useState(LEASE[1].ms);
  const [gate, setGate] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [pinSet, setPinSet] = useState<boolean | null>(null);
  const [copied, setCopied] = useState(false);
  const [linuxArch, setLinuxArch] = useState<string | null>(null);
  const [copiedLinux, setCopiedLinux] = useState(false);
  const [revoking, setRevoking] = useState<GuestRecord | null>(null);
  const [stopping, setStopping] = useState(false);
  const [now, setNow] = useState(() => Date.now());
  const touchTurn = useRef(0);

  const load = () => {
    client.guests()
      .then((answer) => setGuests(answer.guests))
      .catch(() => setGuests(null));
  };

  useEffect(() => {
    load();
    const timer = visibleInterval(load, POLL_MS);
    return () => clearVisibleInterval(timer);
  }, []);

  useEffect(() => {
    if (!link) return;
    const timer = visibleInterval(() => setNow(Date.now()), 1000);
    return () => clearVisibleInterval(timer);
  }, [link]);

  const confirmMake = (pin?: string, proof?: OwnerProof) => run(async () => {
    try {
      const made = await client.guestCreate(lease, pin, proof);
      setLink(made);
      setCopied(false);
      setCopiedLinux(false);
      setLinuxArch(Object.keys(made.linux ?? {})[0] ?? null);
      setGate(false);
      setProblem(null);
    } catch (e) {
      const refused = owner.problem(e);
      if (refused) { setProblem(refused); return; }
      setGate(false);
      throw e;
    }
  }).finally(load);

  const tryBiometric = (enrolPin?: string) => {
    const turn = ++touchTurn.current;
    setProblem(null);
    setWaiting(true);
    void owner.proof(lease, enrolPin).then((proof) => {
      if (turn !== touchTurn.current) return;
      setWaiting(false);
      if (typeof proof === "string") setProblem(proof);
      else void confirmMake(undefined, proof);
    });
  };

  const startMake = () => {
    setProblem(null);
    setGate(true);
    void client.pinStatus()
      .then((answer) => setPinSet((answer as { set?: boolean } | null)?.set ?? null))
      .catch(() => setPinSet(null));
    if (!owner.platformProof) {
      const turn = ++touchTurn.current;
      setWaiting(true);
      void confirmMake().finally(() => {
        if (turn === touchTurn.current) setWaiting(false);
      });
      return;
    }
    tryBiometric();
  };

  const setNewPin = (pin: string) => run(async () => {
    try {
      await client.pinSet(pin);
      setPinSet(true);
      if (owner.platformProof) tryBiometric(pin);
      else startMake();
    } catch (e) {
      setProblem(errText(e));
    }
  });

  const cancelMake = () => run(async () => {
    await client.joinCancel();
    setLink(null);
  }).finally(load);

  const copyLink = () => {
    if (!link) return;
    void navigator.clipboard.writeText(link.command).then(() => setCopied(true)).catch(() => setCopied(false));
  };

  const copyLinux = () => {
    const entry = link?.linux && linuxArch ? link.linux[linuxArch] : null;
    if (!entry) return;
    void navigator.clipboard.writeText(entry.command).then(() => setCopiedLinux(true)).catch(() => setCopiedLinux(false));
  };

  useEffect(() => {
    if (!link) return;
    if (now >= link.expiresAtMs) setLink(null);
  }, [link, now]);

  const approve = (g: GuestRecord) => run(() => client.guestApprove(g.deviceId)).finally(load);

  const confirmRevoke = () => {
    const g = revoking;
    setRevoking(null);
    if (g) void run(() => client.revoke(g.deviceId)).finally(load);
  };

  const confirmStop = () => {
    setStopping(false);
    void run(() => client.guestStopAll()).finally(load);
  };

  /** The PIN card's retry: the platform's proof again, or the whole start again. */
  const retry = () => (owner.platformProof ? tryBiometric() : startMake());
  /** The PIN card's submit: with the platform's proof the PIN enrols it, else the link is made with the PIN. */
  const submitPin = (pin: string) => (owner.platformProof ? tryBiometric(pin) : void confirmMake(pin));
  /** The PIN card's cancel: back to the PIN when the proof is still waiting, else closed. */
  const cancelGate = () => {
    if (waiting) { touchTurn.current++; setWaiting(false); } else setGate(false);
  };

  const setLinuxChoice = (v: string) => { setLinuxArch(v); setCopiedLinux(false); };

  return {
    guests, link, lease, setLease, leases: LEASE, gate, waiting, problem, pinSet, copied, linuxArch, setLinuxChoice,
    copiedLinux, revoking, setRevoking, stopping, setStopping, now, startMake, setNewPin, cancelMake, copyLink, copyLinux,
    approve, confirmRevoke, confirmStop, retry, submitPin, cancelGate, canStopAll: canStopAll(guests, link),
  };
}

export type GuestsPageState = ReturnType<typeof useGuests>;
