// The phone-pairing logic: the code to scan behind the owner's proof and its link, the pairing's end, the sends waiting
// for an answer with their time left, the access of each paired phone and its admin approval. The host owns the commands,
// the link scheme, the owner proof and its card, and every word; the page that draws these lives in the host.
import { useEffect, useRef, useState } from "react";
import { secondsLeft } from "@rightkit/platform-ui/countdown";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "./visible.js";
import type { DevicesOwner, DevicesRun, OwnerProof } from "./devicesPage.js";

export interface PairingStarted {
  pairingId: string;
  expiresAtMs: number;
  secret?: string | null;
  endpointId?: string;
  relayUrl?: string | null;
  addrs?: string[];
}

export type PhoneReadMode = "allow" | "deny";
export type PhoneSendMode = "allow" | "ask" | "deny";

export interface PhoneAccess {
  deviceId: string;
  name: string;
  read?: PhoneReadMode;
  send?: PhoneSendMode;
  admin?: boolean;
  terminal?: boolean;
  desktop?: boolean;
  desktopRelay?: boolean;
  error?: string;
}

export interface PhoneAccessResult {
  relayWorker?: string | null;
  enabled: boolean;
  defaults: { read: PhoneReadMode; send: PhoneSendMode };
  phones: PhoneAccess[];
}

export interface PhoneAsk {
  askId: string;
  deviceId?: string;
  deviceName: string;
  chat: string;
  chatName: string;
  preview: string;
  createdAtMs: number;
}

/** What a phone may do: its own choice, else the default. */
export const phoneModes = (phone: PhoneAccess, defaults: PhoneAccessResult["defaults"]): { read: PhoneReadMode; send: PhoneSendMode } => ({
  read: phone.read ?? defaults.read,
  send: phone.send ?? defaults.send,
});

export interface PhonePairingClient {
  computerName(): Promise<string | null | undefined>;
  phoneAccess(): Promise<PhoneAccessResult>;
  phoneAsks(): Promise<{ asks?: PhoneAsk[] }>;
  pairStart(pin?: string, proof?: OwnerProof): Promise<PairingStarted>;
  pairReject(pairingId: string): Promise<unknown>;
  phoneAccessSet(deviceId: string, change: { read?: PhoneReadMode; send?: PhoneSendMode; terminal?: boolean; desktop?: boolean; desktopRelay?: boolean }): Promise<unknown>;
  relayWorkerSet?(address: string): Promise<unknown>;
  phoneAdminSet(deviceId: string, allow: boolean): Promise<unknown>;
  phoneAnswer(askId: string, allow: boolean): Promise<unknown>;
}

export type PhonePairingOwner = Pick<DevicesOwner, "platformProof" | "proof" | "problem">;

/** A send waiting for an answer, with the whole seconds left to answer it (zero when the window has closed). */
export interface PhoneAskView {
  ask: PhoneAsk;
  left: number;
}

const ASK_WINDOW_MS = 60_000;
const POLL_MS = 2000;

/** The pairing link: the scheme and action, then every fact of the pairing, the computer's name last. */
export function pairingUri(base: string, started: PairingStarted, computer: string): string | null {
  if (!started.endpointId) return null;
  const parts = [
    "v=1",
    `e=${started.endpointId}`,
    `p=${started.pairingId}`,
    `x=${started.expiresAtMs}`,
  ];
  if (started.relayUrl) parts.push(`r=${encodeURIComponent(started.relayUrl)}`);
  if (started.addrs?.length) parts.push(`a=${encodeURIComponent(started.addrs.join(","))}`);
  if (started.secret) parts.push(`s=${started.secret}`);
  parts.push(`n=${encodeURIComponent(computer)}`);
  return `${base}?${parts.join("&")}`;
}

export interface PhonePairingPageOptions {
  pairingOpen: boolean;
  client: PhonePairingClient;
  owner: PhonePairingOwner;
  /** The page's run: the command and the reload after it. */
  run: DevicesRun;
  isListenOff: (error: unknown) => boolean;
  turnOnListen: () => Promise<unknown>;
  /** The pairing link's scheme and action, before the query. */
  linkBase: string;
  /** The name shown until the computer's own is read. */
  unnamedComputer: string;
}

/** The phone-pairing page's state and actions. The page draws the owner gate, the code, the sends and the phones. */
export function usePhonePairing({ pairingOpen, client, owner, run, isListenOff, turnOnListen, linkBase, unnamedComputer }: PhonePairingPageOptions) {
  const [started, setStarted] = useState<PairingStarted | null>(null);
  const [computer, setComputer] = useState(unnamedComputer);
  const [listenOff, setListenOff] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [access, setAccess] = useState<PhoneAccessResult | null>(null);
  const [asks, setAsks] = useState<PhoneAsk[]>([]);
  const [now, setNow] = useState(() => Date.now());
  const [revoking, setRevoking] = useState<string | null>(null);
  const [adminNote, setAdminNote] = useState<string | null>(null);
  const [gate, setGate] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const touchTurn = useRef(0);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    void client.computerName().then((n) => n && setComputer(n)).catch(() => undefined);
  }, []);

  useEffect(() => {
    const load = () => {
      client.phoneAccess().then(setAccess).catch(() => setAccess(null));
      client.phoneAsks().then((a) => setAsks(a.asks ?? [])).catch(() => setAsks([]));
      setNow(Date.now());
    };
    load();
    const timer = visibleInterval(load, POLL_MS);
    return () => clearVisibleInterval(timer);
  }, []);

  useEffect(() => {
    if (started && (now >= started.expiresAtMs || pairingOpen)) setStarted(null);
  }, [now, started, pairingOpen]);

  const uri = started ? pairingUri(linkBase, started, computer) : null;

  const confirm = (pin?: string, proof?: OwnerProof) => run(async () => {
    setError(null);
    setListenOff(false);
    try {
      setStarted(await client.pairStart(pin, proof));
      setGate(false);
      setProblem(null);
    } catch (e) {
      const refused = owner.problem(e);
      if (refused) { setProblem(refused); return; }
      setGate(false);
      if (isListenOff(e)) setListenOff(true);
      else setError(errText(e));
    }
  });

  const startPair = () => {
    setProblem(null);
    setGate(true);
    if (!owner.platformProof) return;
    const turn = ++touchTurn.current;
    setWaiting(true);
    void owner.proof("join", null).then((proof) => {
      if (turn !== touchTurn.current) return;
      setWaiting(false);
      if (typeof proof === "string") setProblem(proof);
      else void confirm(undefined, proof);
    });
  };

  /** The gate's cancel: back to the PIN when the proof is still waiting, else closed. */
  const cancelGate = () => {
    if (waiting) { touchTurn.current++; setWaiting(false); } else setGate(false);
  };

  const cancel = () => run(async () => {
    if (!started) return;
    await client.pairReject(started.pairingId);
    setStarted(null);
  });

  const turnOn = () => run(async () => {
    await turnOnListen();
    setListenOff(false);
  });

  const setRelayWorker = (address: string) =>
    run(async () => {
      await client.relayWorkerSet?.(address);
      setAccess(await client.phoneAccess());
    });
  const setMode = (p: PhoneAccess, change: { read?: PhoneReadMode; send?: PhoneSendMode; terminal?: boolean; desktop?: boolean; desktopRelay?: boolean }) =>
    run(async () => {
      await client.phoneAccessSet(p.deviceId, change);
      setAccess(await client.phoneAccess());
    });

  const setAdmin = (p: PhoneAccess, allow: boolean) =>
    run(async () => {
      setAdminNote(null);
      try {
        await client.phoneAdminSet(p.deviceId, allow);
        setRevoking(null);
      } catch (e) {
        setRevoking(null);
        setAdminNote(errText(e));
      }
      setAccess(await client.phoneAccess());
    });

  /** Admin approvals turn on at once; turning them off is asked again first (`revoking`). */
  const chooseAdmin = (p: PhoneAccess, on: boolean) => {
    if (on) void setAdmin(p, true);
    else setRevoking(p.deviceId);
  };
  /** The answer that keeps the approvals: closes the question and shows `note`. */
  const keepAdmin = (note: string) => {
    setRevoking(null);
    setAdminNote(note);
  };

  const answer = (ask: PhoneAsk, allow: boolean) => run(async () => {
    await client.phoneAnswer(ask.askId, allow);
    setAsks((cur) => cur.filter((a) => a.askId !== ask.askId));
  });

  const askViews: PhoneAskView[] = asks.map((ask) => ({ ask, left: secondsLeft(ask.createdAtMs + ASK_WINDOW_MS, now) }));

  return {
    started, uri, listenOff, error, access, asks: askViews, now, revoking, setRevoking, adminNote, setAdminNote, gate, waiting, problem,
    startPair, cancelGate, confirm, cancel, turnOn, setMode, setRelayWorker, setAdmin, chooseAdmin, keepAdmin, answer,
  };
}
