// The paired-devices page's logic: the device list, the owner keys and the peer-run grants, read and polled; the add and
// join flows; a pairing request behind the owner's proof; admit, allow, revoke and the owner-key actions; and the wording
// facts of each row. The host owns the commands, the owner proof and its card, the platform rules and every word; the
// page that draws these lives in the host.
import { useEffect, useRef, useState } from "react";
import { formatCountdown, secondsLeft } from "@rightkit/platform-ui/countdown";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

export const DEVICE_GRANT_CLASSES = ["reversible", "irreversible-destruction", "spend", "publication"] as const;
export type DeviceGrantClass = (typeof DEVICE_GRANT_CLASSES)[number];

export interface DeviceRecord {
  deviceId: string;
  name: string;
  platform: string;
  role?: string;
  keyFingerprint: string | null;
  state: string;
  grants: string[];
  grantsExpireAtMs: number | null;
  revision: number;
  linkUp: boolean | null;
  admit?: boolean;
}

export interface PendingPairing {
  pairingId: string;
  code: string;
  stage: "code" | "confirm";
  deviceName: string;
  platform: string;
  deviceId: string;
  keyFingerprint: string;
  expiresAtMs: number;
}

export interface JoinCreated {
  token: string;
  command: string;
  pairingId: string;
  expiresAtMs: number;
}

/** What a host answers after joining another computer. */
export interface JoinedHost {
  state: string;
  deviceId: string;
  hostName: string;
}

export interface OwnerProof {
  challenge: string;
  sig: unknown;
}

export interface PeerRunGrant {
  deviceId: string;
  callerDeviceId?: string;
  targetDeviceId?: string;
  capability?: string;
  name: string;
  allowedRepos: string[];
  sinceSecs: number;
}

export interface OwnerKey {
  keyId: string;
  device: string;
  dev?: boolean;
  bound?: boolean;
}

export interface DevicesClient {
  list(): Promise<{ devices: DeviceRecord[] }>;
  ownerKeys(): Promise<{ keys?: OwnerKey[]; ownerCheck?: { weaker?: boolean }; bindDue?: boolean }>;
  pending(): Promise<{ open: boolean; pending: PendingPairing | null }>;
  joinCreate(pin?: string, proof?: OwnerProof): Promise<JoinCreated>;
  joinCancel(): Promise<unknown>;
  joinWith(token: string): Promise<{ hostName: string }>;
  pairApprove(pairingId: string, pin?: string, proof?: OwnerProof): Promise<unknown>;
  pairReject(pairingId: string): Promise<unknown>;
  admitSet(deviceId: string, allowed: boolean, pin?: string, proof?: OwnerProof): Promise<unknown>;
  grantsSet(deviceId: string, revision: number, grants: DeviceGrantClass[], expiresAtMs: number | null): Promise<unknown>;
  revoke(deviceId: string): Promise<unknown>;
  ownerKeyRevoke(keyId: string, pin: string): Promise<unknown>;
  peerRunGrants(): Promise<{ grants: PeerRunGrant[] }>;
  peerRunRevoke(deviceId: string): Promise<unknown>;
}

export interface DevicesOwner {
  /** This platform proves the owner with its own check before a PIN is asked. */
  platformProof: boolean;
  /** The proof, or the sentence saying why there is none. */
  proof(op: "join" | "approve", pairingId: string | null): Promise<OwnerProof | string>;
  /** Enrol this computer's owner key; null or the sentence saying why not. */
  confirmKey(): Promise<string | null>;
  /** The sentence of an owner-check refusal; null for any other error. */
  problem(error: unknown): string | null;
  pinOnly(): boolean;
}

export type DevicesRun = (work: () => Promise<unknown>) => Promise<void>;

export interface DevicesLabels {
  active: string;
  approveThisDevice: string;
  countdownLeft: (time: string) => string;
  deviceDetail: (platform: string, id: string, key: string, grants: string) => string;
  deviceJoined: (name: string) => string;
  fingerprintNotReported: string;
  grantsUntil: (text: string, time: string) => string;
  joinCommandNote: (countdownSuffix: string) => string;
  joinExpired: string;
  joined: (host: string) => string;
  letAddDevices: (name: string) => string;
  linkDown: string;
  linkUp: string;
  listenOnAddAgain: string;
  noGrants: string;
  permanentDeletionTitle: string;
  platformIos: string;
  platformLinux: string;
  platformMac: string;
  platformNotReported: string;
  platformWindows: string;
  publishingTitle: string;
  removeOwnerKey: string;
  reversibleTitle: string;
  revoked: string;
  spendingTitle: string;
  stopAddDevices: (name: string) => string;
  unnamedDevice: string;
}

/** A device as the page shows it. */
export interface DeviceView {
  id: string;
  name: string;
  platform: string;
  fingerprint: string | null;
  revoked: boolean;
  linkUp: boolean | null;
  revision: number;
  grants: string[];
  expiresAtMs: number | null;
  admit: boolean;
}

const platformNames = (s: DevicesLabels): Record<string, string> => ({
  mac: s.platformMac,
  windows: s.platformWindows,
  linux: s.platformLinux,
  ios: s.platformIos,
});

export function platformName(s: DevicesLabels, p: string | null | undefined): string {
  if (!p) return s.platformNotReported;
  return platformNames(s)[p] ?? p;
}

const grantText = (s: DevicesLabels): Record<DeviceGrantClass, string> => ({
  reversible: s.reversibleTitle,
  "irreversible-destruction": s.permanentDeletionTitle,
  spend: s.spendingTitle,
  publication: s.publishingTitle,
});

const POLL_MS = 3000;

/** An eight-digit code as two groups of four, with a space. */
export function formatCode(code: string): string {
  return /^\d{8}$/.test(code) ? `${code.slice(0, 4)} ${code.slice(4)}` : code;
}

function toView(s: DevicesLabels, raw: DeviceRecord): DeviceView {
  return {
    id: raw.deviceId ?? "unknown",
    name: raw.name?.trim() || raw.deviceId || s.unnamedDevice,
    platform: raw.platform ?? "",
    fingerprint: raw.keyFingerprint ?? null,
    revoked: raw.state === "revoked",
    linkUp: typeof raw.linkUp === "boolean" ? raw.linkUp : null,
    revision: raw.revision,
    grants: raw.grants ?? [],
    expiresAtMs: raw.grantsExpireAtMs ?? null,
    admit: raw.admit === true,
  };
}

const clock = (ms: number, locale: string | undefined): string => new Date(ms).toLocaleTimeString(locale, { hour: "2-digit", minute: "2-digit" });

/** The time left until `ms`, as `formatCountdown` words it, or `expired`. */
export function countdown(ms: number, now: number): string {
  const left = secondsLeft(ms, now);
  return left === 0 ? "expired" : formatCountdown(left);
}

/** True while the device holds the reversible grant, and the grant has not run out. */
export function isAllowed(d: DeviceView): boolean {
  return d.grants.includes("reversible") && (d.expiresAtMs === null || d.expiresAtMs > Date.now());
}

function grantsSummary(s: DevicesLabels, d: DeviceView, locale: string | undefined): string {
  if (d.grants.length === 0) return s.noGrants;
  const texts = grantText(s);
  const names = DEVICE_GRANT_CLASSES.filter((c) => d.grants.includes(c)).map((c) => texts[c].toLowerCase());
  const text = names.join(", ");
  return d.expiresAtMs ? s.grantsUntil(text, clock(d.expiresAtMs, locale)) : text;
}

/** The second line of a device row: platform, id, key fingerprint and grants. */
export function deviceDetail(s: DevicesLabels, d: DeviceView, locale: string | undefined): string {
  return s.deviceDetail(platformName(s, d.platform), d.id, d.fingerprint ?? s.fingerprintNotReported, grantsSummary(s, d, locale));
}

/** The status word of a device row. */
export function deviceStatus(s: DevicesLabels, d: DeviceView): string {
  if (d.revoked) return s.revoked;
  if (d.linkUp === null) return s.active;
  return d.linkUp ? s.linkUp : s.linkDown;
}

/** The note under a join command: how long it works. */
export function joinNote(s: DevicesLabels, joinCmd: JoinCreated, now: number): string {
  return s.joinCommandNote(now >= joinCmd.expiresAtMs ? "" : ` ${s.countdownLeft(countdown(joinCmd.expiresAtMs, now))}`);
}

/** Reads the token out of a pasted join command; text without `command` in front comes back trimmed. */
export const joinTokenOf = (command: string) => (pasted: string): string => {
  const text = pasted.trim();
  const rest = text.slice(command.length);
  return text.startsWith(command) && /^\s/.test(rest) ? rest.trimStart() : text;
};

/** Whether a device of this platform may let other devices in: only a computer with an owner check. */
export const canAdmitDevices = (platform: string): boolean => /^(mac|macos|windows)$/.test(platform);

/** The time left on a pairing request, or null when it has no end. */
export function pendingLeft(pending: PendingPairing, now: number): string | null {
  return pending.expiresAtMs ? countdown(pending.expiresAtMs, now) : null;
}

/** False only while the host reports the link to a device as down. */
export const linkUsable = (d: Pick<DeviceView, "linkUp">): boolean => d.linkUp !== false;

/** What can be done with a device in the list; nothing once it is revoked. */
export function deviceActions(d: DeviceView): { admitted: boolean; mayAdmit: boolean; access: "allow" | "deny" } | null {
  if (d.revoked) return null;
  return { admitted: d.admit, mayAdmit: canAdmitDevices(d.platform), access: isAllowed(d) ? "allow" : "deny" };
}

/** A pairing request waits for the code to be typed on the other device, then for the approval here. */
export const canApprovePairing = (pending: Pick<PendingPairing, "stage">): boolean => pending.stage !== "code";

export interface DevicesPageOptions {
  client: DevicesClient;
  owner: DevicesOwner;
  labels: DevicesLabels;
  /** The kinds of owner key this page lists. */
  keyKinds: readonly string[];
  /** The token in what the user pasted. */
  joinToken: (pasted: string) => string;
  isListenOff: (error: unknown) => boolean;
  turnOnListen: () => Promise<unknown>;
  onPairingRequest: (listener: () => void) => () => void;
}

/** The devices that still have access: the list without the revoked ones, empty while it is unread. */
export function activeDevices(devices: DeviceView[] | null): DeviceView[] {
  return (devices ?? []).filter((d) => !d.revoked);
}

/** The paired-devices page's state and actions. The page draws the owner gate, the pairing request, the lists and the cards. */
export function useDevicesPage({ client, owner, labels: t, keyKinds, joinToken, isListenOff, turnOnListen, onPairingRequest }: DevicesPageOptions) {
  const [devices, setDevices] = useState<DeviceView[] | null>(null);
  const [pending, setPending] = useState<PendingPairing | null>(null);
  const [joinCmd, setJoinCmd] = useState<JoinCreated | null>(null);
  const [gate, setGate] = useState(false);
  const [waiting, setWaiting] = useState(false);
  const touchTurn = useRef(0);
  const [problem, setProblem] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [pasted, setPasted] = useState("");
  const baseline = useRef<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  // Kept apart from `error`: the read that follows an action must not erase why it failed.
  const [actionError, setActionError] = useState<string | null>(null);
  const [listenOff, setListenOff] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [revoking, setRevoking] = useState<DeviceView | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [ownerGate, setOwnerGate] = useState<{ title: string; submit: (pin: string) => void } | null>(null);
  const [ownerNote, setOwnerNote] = useState<string | null>(null);
  const [ownerWaiting, setOwnerWaiting] = useState(false);
  const ownerTurn = useRef(0);
  const [ownerKeys, setOwnerKeys] = useState<OwnerKey[]>([]);
  const [bindNote, setBindNote] = useState<string | null>(null);
  const [bindDue, setBindDue] = useState(false);
  const [ownerWeaker, setOwnerWeaker] = useState(false);

  const load = () => {
    client.list()
      .then((answer) => { setDevices(answer.devices.map((raw) => toView(t, raw))); setError(null); })
      .catch((e) => { setDevices(null); setError(errText(e)); });
    client.ownerKeys()
      .then((a) => {
        setOwnerKeys((a.keys ?? []).filter((k) => keyKinds.includes(k.device)));
        setOwnerWeaker(a.ownerCheck?.weaker === true);
        setBindDue(a.bindDue === true);
      })
      .catch(() => { setOwnerKeys([]); setOwnerWeaker(false); setBindDue(false); });
    client.pending()
      .then((answer) => setPending(answer.open ? answer.pending : null))
      .catch(() => setPending(null));
  };

  const confirmKey = async () => {
    setBusy(true);
    setBindNote(null);
    const refused = await owner.confirmKey();
    setBindNote(refused);
    setBusy(false);
    load();
  };

  useEffect(() => {
    if (bindDue) void confirmKey();
  }, [bindDue]);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, POLL_MS);
    return () => clearVisibleInterval(timer);
  }, []);

  const expiresAt = pending?.expiresAtMs ?? joinCmd?.expiresAtMs ?? null;
  useEffect(() => {
    if (expiresAt == null) return;
    const timer = visibleInterval(() => setNow(Date.now()), 1000);
    return () => clearVisibleInterval(timer);
  }, [expiresAt]);

  const run = async (work: () => Promise<unknown>) => {
    setBusy(true);
    setActionError(null);
    try {
      await work();
    } catch (e) {
      setActionError(errText(e));
    } finally {
      setBusy(false);
      load();
    }
  };

  const confirmAdd = (pin?: string, proof?: OwnerProof) => run(async () => {
    setListenOff(false);
    setNotice(null);
    try {
      const made = await client.joinCreate(pin, proof);
      baseline.current = new Set((devices ?? []).map((d) => d.id));
      setJoinCmd(made);
      setCopied(false);
      setGate(false);
      setProblem(null);
    } catch (e) {
      const refused = owner.problem(e);
      if (refused) { setProblem(refused); return; }
      setGate(false);
      if (!isListenOff(e)) throw e;
      setListenOff(true);
    }
  });

  const startAdd = () => {
    setProblem(null);
    setGate(true);
    if (!owner.platformProof) return;
    const turn = ++touchTurn.current;
    setWaiting(true);
    void owner.proof("join", null).then((proof) => {
      if (turn !== touchTurn.current) return;
      setWaiting(false);
      if (typeof proof === "string") setProblem(proof);
      else void confirmAdd(undefined, proof);
    });
  };
  const useTypedPin = () => { touchTurn.current++; setWaiting(false); };

  const pairNow = useRef<() => void>(() => {});
  pairNow.current = () => { if (!busy && joinCmd === null && !gate) startAdd(); };
  useEffect(() => onPairingRequest(() => pairNow.current()), []);

  const cancelAdd = () => run(async () => {
    await client.joinCancel();
    setJoinCmd(null);
  });

  const copyCommand = () => {
    if (!joinCmd) return;
    void navigator.clipboard.writeText(joinCmd.command).then(() => setCopied(true)).catch(() => setCopied(false));
  };

  const joinPasted = () => run(async () => {
    const text = joinToken(pasted);
    setNotice(null);
    const joined = await client.joinWith(text);
    setPasted("");
    setNotice(t.joined(joined.hostName));
  });

  useEffect(() => {
    if (!joinCmd || !devices) return;
    const fresh = devices.find((d) => !d.revoked && !baseline.current.has(d.id));
    if (fresh) {
      setNotice(t.deviceJoined(fresh.name));
      setJoinCmd(null);
    } else if (now >= joinCmd.expiresAtMs) {
      setNotice(t.joinExpired);
      setJoinCmd(null);
    }
  }, [devices, joinCmd, now]);

  const turnOn = () => run(async () => {
    await turnOnListen();
    setListenOff(false);
    setNotice(t.listenOnAddAgain);
  });

  const ownerRun = async (
    title: string,
    op: "join" | "approve",
    pairingId: string | null,
    call: (pin?: string, proof?: OwnerProof) => Promise<unknown>,
    pinOnlyAsked = false,
  ) => {
    const pinOnly = pinOnlyAsked || owner.pinOnly();
    const attempt = (pin?: string, proof?: OwnerProof) => run(async () => {
      try {
        await call(pin, proof);
        setOwnerGate(null);
        setOwnerNote(null);
      } catch (e) {
        const refused = owner.problem(e);
        if (refused) {
          setOwnerGate({ title, submit: (typed) => void attempt(typed) });
          setOwnerNote(refused);
          return;
        }
        setOwnerGate(null);
        throw e;
      }
    });
    setOwnerNote(null);
    if (owner.platformProof && !pinOnly) {
      setOwnerGate({ title, submit: (typed) => void attempt(typed) });
      const turn = ++ownerTurn.current;
      setOwnerWaiting(true);
      const proof = await owner.proof(op, pairingId);
      if (turn !== ownerTurn.current) return;
      setOwnerWaiting(false);
      if (typeof proof === "string") setOwnerNote(proof);
      else await attempt(undefined, proof);
    } else if (pinOnly) {
      setOwnerGate({ title, submit: (typed) => void attempt(typed) });
    } else {
      await attempt();
    }
  };
  const ownerPinInstead = () => { ownerTurn.current++; setOwnerWaiting(false); };

  const approve = (p: PendingPairing) =>
    ownerRun(t.approveThisDevice, "approve", p.pairingId, (pin, proof) => client.pairApprove(p.pairingId, pin, proof));

  const setAdmit = (d: DeviceView, allowed: boolean) =>
    ownerRun(allowed ? t.letAddDevices(d.name) : t.stopAddDevices(d.name), "join", null,
      (pin, proof) => client.admitSet(d.id, allowed, pin, proof));

  const setAccess = (d: DeviceView, allow: boolean) => {
    if (allow && isAllowed(d)) return;
    void run(() => client.grantsSet(d.id, d.revision, allow ? ["reversible"] : [], null));
  };

  const reject = (p: PendingPairing) => run(async () => {
    await client.pairReject(p.pairingId);
  });

  const confirmRevoke = () => {
    const target = revoking;
    setRevoking(null);
    if (!target) return;
    void run(() => client.revoke(target.id));
  };

  const removeKey = (k: OwnerKey) =>
    ownerRun(t.removeOwnerKey, "join", null, (pin) => client.ownerKeyRevoke(k.keyId, pin ?? ""), true);

  /** The owner gate's cancel: back to the PIN when the proof is still waiting, else closed. */
  const cancelOwnerGate = () => {
    if (ownerWaiting) ownerPinInstead();
    else { ownerTurn.current++; setOwnerGate(null); setOwnerNote(null); }
  };

  /** The add gate's cancel: back to the PIN when the proof is still waiting, else closed. */
  const cancelAddGate = () => (waiting ? useTypedPin() : setGate(false));

  return {
    devices, active: activeDevices(devices), pending, joinCmd, gate, waiting, problem, copied, pasted, setPasted, canJoin: pasted.trim() !== "", error: actionError ?? error, listenOff, notice, busy,
    revoking, setRevoking, now, ownerGate, ownerNote, ownerWaiting, ownerKeys, bindNote, ownerWeaker,
    run, confirmAdd, cancelAddGate, cancelAdd, copyCommand, joinPasted, turnOn, confirmKey, removeKey,
    cancelOwnerGate, approve, reject, setAdmit, setAccess, confirmRevoke,
  };
}

/** The peer-run grants, read once; `reload` reads again. */
export function usePeerRunGrants(client: DevicesClient): { grants: PeerRunGrant[]; reload: () => void; revoke: (deviceId: string, run: DevicesRun) => void } {
  const [grants, setGrants] = useState<PeerRunGrant[]>([]);
  const load = () => {
    client.peerRunGrants().then((a) => setGrants(Array.isArray(a?.grants) ? a.grants : [])).catch(() => setGrants([]));
  };
  useEffect(load, []);
  const revoke = (deviceId: string, run: DevicesRun) =>
    void run(async () => {
      await client.peerRunRevoke(deviceId);
      load();
    });
  return { grants, reload: load, revoke };
}

/** How one part of a window asks another to start pairing: `request` calls every listener; `onRequest` returns its stop. */
export function createPairingRequests() {
  const listeners = new Set<() => void>();
  return {
    request: (): void => {
      listeners.forEach((listener) => listener());
    },
    onRequest: (listener: () => void): (() => void) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };
}
