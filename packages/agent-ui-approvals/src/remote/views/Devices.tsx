import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Badge, Button, ConfirmDialog, Select, Toggle } from "@rightkit/react-shell/react";
import {
  DEVICE_GRANT_CLASSES,
  devicesApi,
  isListenOff,
  LISTEN_OFF_SENTENCE,
  setNotchSetting,
  type DeviceGrantClass,
  type DeviceRecord,
  type JoinCreated,
  type OwnerProof,
  type PendingPairing,
} from "../api.js";
import { formatCountdown, secondsLeft } from "@rightkit/platform-ui/countdown";
import { clearVisibleInterval, visibleInterval } from "@rightkit/system-ui/visible";
import { SettingRow, SettingsGroup, SettingsSearchSection } from "@rightkit/settings-ui/core";
import { openSectionLabel } from "./settingsKit.js";
import { PhonePairing, type PhonePairingProps } from "./PhonePairing.js";
import { BrowserLogins } from "./BrowserLogins.js";
import { OwnerPinCard, confirmOwnerKey, onMac, ownerProblem, touchIdProof } from "./OwnerPin.js";
import { GuestsGroup } from "./Guests.js";
import { hostAppName } from "../../appName.js";

interface DeviceView {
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

/**
 * Every user-visible string of the view. A host passes its own catalog section (any subset);
 * missing keys fall back to the English defaults, which read the product name from `hostAppName()`.
 */
export interface DevicesStrings {
  title: string;
  addDevice: string;
  addDeviceDescription: string;
  turnOnListen: string;
  listenOnAddAgain: string;
  joinExpired: string;
  deviceJoined: (name: string) => string;
  joined: (host: string) => string;
  runOnAddedComputer: string;
  joinCommandNote: (countdownSuffix: string) => string;
  countdownLeft: (time: string) => string;
  copied: string;
  copy: string;
  cancel: string;
  join: string;
  joinDevice: string;
  joinDeviceDescription: string;
  joinCommandLabel: string;
  joinPlaceholder: string;
  readingPaired: string;
  noPairedDevices: string;
  pairToSeeHere: string;
  pairedDevices: string;
  platformNotReported: string;
  platformMac: string;
  platformWindows: string;
  platformLinux: string;
  platformIos: string;
  unnamedDevice: string;
  fingerprintNotReported: string;
  noGrants: string;
  grantsUntil: (text: string, time: string) => string;
  deviceDetail: (platform: string, id: string, key: string, grants: string) => string;
  revoked: string;
  active: string;
  linkUp: string;
  linkDown: string;
  canAddDevices: string;
  closeGrants: string;
  grants: string;
  revoke: string;
  ownerCheckKeys: string;
  windowsHelloKey: string;
  touchIdKey: string;
  ownerKeyDescription: (keyId: string) => string;
  confirmOwnerKey: string;
  remove: string;
  weakerProtection: string;
  weakerDescription: string;
  weaker: string;
  revokeTitle: (name: string) => string;
  revokeDescription: string;
  approveThisDevice: string;
  letAddDevices: (name: string) => string;
  stopAddDevices: (name: string) => string;
  removeOwnerKey: string;
  pairingRequest: string;
  pairingCode: string;
  approveQuestion: string;
  typeCodeOther: string;
  approveOnlyIfMatch: string;
  codeLabel: string;
  nameChosenByOther: string;
  platformLabel: string;
  deviceIdLabel: string;
  keyFingerprintLabel: string;
  approve: string;
  reject: string;
  codeExpired: string;
  expiresIn: (left: string) => string;
  reversibleTitle: string;
  reversibleNote: string;
  permanentDeletionTitle: string;
  permanentDeletionNote: string;
  spendingTitle: string;
  spendingNote: string;
  publishingTitle: string;
  publishingNote: string;
  expiryNone: string;
  expiryHour: string;
  expiryDay: string;
  expiryWeek: string;
  grantsFor: (name: string) => string;
  grantForDevice: (title: string, name: string) => string;
  expires: string;
  currentlyEnds: (time: string) => string;
  expiryDefault: string;
  grantExpiryFor: (name: string) => string;
  saveGrants: string;
  saveGrantsDescription: string;
  listenOff: string;
}

export function defaultDevicesStrings(app: string = hostAppName()): DevicesStrings {
  return {
    title: "Devices",
    addDevice: "Add a device",
    addDeviceDescription: `Asks for your ${app} PIN here, then shows one command. Run it on the computer you are adding; nothing is asked there and no code is typed. The command works once, for ten minutes. A new device may request nothing until you give it grants.`,
    turnOnListen: "Turn on Accept device links",
    listenOnAddAgain: "Accept device links is on. Add a device again.",
    joinExpired: "The join command expired. Add a device again for a new one.",
    deviceJoined: (name) => `${name} joined.`,
    joined: (host) => `Joined ${host}. It may request nothing until its owner gives grants.`,
    runOnAddedComputer: "Run this on the computer you are adding",
    joinCommandNote: (countdownSuffix) => `Works once. Anyone who has it can join until it expires${countdownSuffix}, so share it only with that computer. On a computer with the ${app} hub, choose Join a device and paste it.`,
    countdownLeft: (time) => `(${time} left)`,
    copied: "Copied",
    copy: "Copy",
    cancel: "Cancel",
    join: "Join",
    joinDevice: "Join a device",
    joinDeviceDescription: "Paste the command another computer's Add a device shows. Nothing else is asked on this computer: the command is the proof.",
    joinCommandLabel: "Join command",
    joinPlaceholder: "pulse-join:1:...",
    readingPaired: "Reading paired devices…",
    noPairedDevices: "No paired devices",
    pairToSeeHere: "Pair a computer to see it here. Pairing grants nothing by itself.",
    pairedDevices: "Paired devices",
    platformNotReported: "Platform not reported",
    platformMac: "Mac",
    platformWindows: "Windows",
    platformLinux: "Linux",
    platformIos: "iOS",
    unnamedDevice: "Unnamed device",
    fingerprintNotReported: "fingerprint not reported",
    noGrants: "none",
    grantsUntil: (text, time) => `${text}, until ${time}`,
    deviceDetail: (platform, id, key, grants) => `${platform} · ${id} · key ${key} · grants: ${grants}`,
    revoked: "Revoked",
    active: "Active",
    linkUp: "Link up",
    linkDown: "Link down",
    canAddDevices: "Can add devices",
    closeGrants: "Close grants",
    grants: "Grants",
    revoke: "Revoke",
    ownerCheckKeys: "Owner-check keys",
    windowsHelloKey: "Windows Hello key",
    touchIdKey: "Mac Touch ID key",
    ownerKeyDescription: (keyId) => `Confirms you when you add or approve a device. Key ${keyId}. Removing it asks for your ${app} PIN; the next check enrols a new key.`,
    confirmOwnerKey: "Confirm owner key",
    remove: "Remove",
    weakerProtection: "Weaker protection",
    weakerDescription: `This computer keeps its owner-check keys in a file that other programs running as your account could rewrite. Other devices trust them for the circle. Install the elevated ${app} service (pulse admin install-service, one Windows confirmation) and they are kept where only administrators can change them.`,
    weaker: "Weaker",
    revokeTitle: (name) => `Revoke ${name}?`,
    revokeDescription: "This device loses its trust here at once: its requests are refused and its link closes. Pairing it again needs a new code and a new approval.",
    approveThisDevice: "Approve this device",
    letAddDevices: (name) => `Let ${name} add devices`,
    stopAddDevices: (name) => `Stop ${name} adding devices`,
    removeOwnerKey: "Remove this owner-check key",
    pairingRequest: "Pairing request",
    pairingCode: "Pairing code",
    approveQuestion: "Approve this device?",
    typeCodeOther: "Type this code on the other computer.",
    approveOnlyIfMatch: "Approve only if this code and fingerprint match the other computer.",
    codeLabel: "Code",
    nameChosenByOther: "Name (chosen by the other computer, not verified)",
    platformLabel: "Platform",
    deviceIdLabel: "Device id",
    keyFingerprintLabel: "Key fingerprint",
    approve: "Approve",
    reject: "Reject",
    codeExpired: "This code has expired.",
    expiresIn: (left) => `Expires in ${left}.`,
    reversibleTitle: "Reversible actions",
    reversibleNote: "Can be undone later. Off by default: a new device may request nothing.",
    permanentDeletionTitle: "Permanent deletion",
    permanentDeletionNote: "Cannot be recalled. Off by default. Even when on, each act still asks you.",
    spendingTitle: "Spending money",
    spendingNote: "Moves money or a financial asset. Off by default. Even when on, each act still asks you.",
    publishingTitle: "Publishing or sending out",
    publishingNote: "Makes private content public, or sends it outside your accounts. Off by default. Even when on, each act still asks you.",
    expiryNone: "No expiry",
    expiryHour: "1 hour",
    expiryDay: "1 day",
    expiryWeek: "7 days",
    grantsFor: (name) => `Grants for ${name}`,
    grantForDevice: (title, name) => `${title} for ${name}`,
    expires: "Expires",
    currentlyEnds: (time) => `Currently ends ${time}. Save replaces the grants and their expiry. Default: No expiry.`,
    expiryDefault: "Default: No expiry. Save replaces the grants and their expiry.",
    grantExpiryFor: (name) => `Grant expiry for ${name}`,
    saveGrants: "Save grants",
    saveGrantsDescription: "Saved to this device's record; the engine refuses it if the device changed since it was read.",
    listenOff: LISTEN_OFF_SENTENCE,
  };
}

const platformName = (s: DevicesStrings, p: string | null | undefined): string => {
  if (!p) return s.platformNotReported;
  const names: Record<string, string> = {
    mac: s.platformMac,
    windows: s.platformWindows,
    linux: s.platformLinux,
    ios: s.platformIos,
  };
  return names[p] ?? p;
};

const grantText = (s: DevicesStrings): Record<DeviceGrantClass, { title: string; note: string }> => ({
  reversible: { title: s.reversibleTitle, note: s.reversibleNote },
  "irreversible-destruction": { title: s.permanentDeletionTitle, note: s.permanentDeletionNote },
  spend: { title: s.spendingTitle, note: s.spendingNote },
  publication: { title: s.publishingTitle, note: s.publishingNote },
});

const expiryOptions = (s: DevicesStrings): { label: string; ms: number | null }[] => [
  { label: s.expiryNone, ms: null },
  { label: s.expiryHour, ms: 60 * 60 * 1000 },
  { label: s.expiryDay, ms: 24 * 60 * 60 * 1000 },
  { label: s.expiryWeek, ms: 7 * 24 * 60 * 60 * 1000 },
];

const POLL_MS = 3000;

function message(e: unknown): string {
  return typeof e === "string" ? e : e instanceof Error ? e.message : String(e);
}

export function formatCode(code: string): string {
  return /^\d{8}$/.test(code) ? `${code.slice(0, 4)} ${code.slice(4)}` : code;
}

function toView(s: DevicesStrings, raw: DeviceRecord): DeviceView {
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

const clock = (ms: number): string => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

function countdown(ms: number, now: number): string {
  const left = secondsLeft(ms, now);
  return left === 0 ? "expired" : formatCountdown(left);
}

function grantsSummary(s: DevicesStrings, d: DeviceView): string {
  if (d.grants.length === 0) return s.noGrants;
  const texts = grantText(s);
  const names = DEVICE_GRANT_CLASSES.filter((c) => d.grants.includes(c)).map((c) => texts[c].title.toLowerCase());
  const text = names.join(", ");
  return d.expiresAtMs ? s.grantsUntil(text, clock(d.expiresAtMs)) : text;
}

/** Class names on the view's groups and rows; each replaces the default named beside it. */
export interface DevicesClassNames {
  /** Each settings group (default `ck-sgroup`). */
  group?: string;
  /** The rows box inside a group (default `ck-card`). */
  rows?: string;
}

export interface DevicesSectionProps {
  onOpen: (id: string) => void;
  browserOn?: boolean;
  strings?: Partial<DevicesStrings>;
  classNames?: DevicesClassNames;
  /** Saves a notch setting (here, turning on Accept device links); a host whose save reports refusals passes its own. */
  setSetting?: (key: string, value: unknown) => Promise<unknown>;
  /** How the owner is checked: "pin" skips Touch ID and Windows Hello. Default "both". */
  ownerCheck?: () => "both" | "hello" | "pin";
  /** Passed to the embedded phone pairing. */
  phonePairing?: Pick<PhonePairingProps, "strings" | "classNames" | "children">;
  /** Replaces the embedded guests group. */
  guests?: ReactNode;
  /** Replaces the embedded browser logins list, given the devices it may share with. */
  browserLogins?: (devices: { id: string; name: string }[]) => ReactNode;
}

export function DevicesSection({ onOpen, browserOn = false, strings, classNames, setSetting = setNotchSetting, ownerCheck = () => "both", phonePairing, guests, browserLogins }: DevicesSectionProps) {
  const s = useMemo(() => ({ ...defaultDevicesStrings(), ...strings }), [strings]);
  const cn = { group: classNames?.group ?? "ck-sgroup", rows: classNames?.rows ?? "ck-card" };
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
  const [listenOff, setListenOff] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<DeviceView | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [ownerGate, setOwnerGate] = useState<{ title: string; submit: (pin: string) => void } | null>(null);
  const [ownerNote, setOwnerNote] = useState<string | null>(null);
  const [ownerWaiting, setOwnerWaiting] = useState(false);
  const ownerTurn = useRef(0);
  const [ownerKeys, setOwnerKeys] = useState<{ keyId: string; device: string; bound?: boolean }[]>([]);
  const [bindNote, setBindNote] = useState<string | null>(null);
  const [bindDue, setBindDue] = useState(false);
  const [ownerWeaker, setOwnerWeaker] = useState(false);

  const load = () => {
    devicesApi.list()
      .then((answer) => { setDevices(answer.devices.map((raw) => toView(s, raw))); setError(null); })
      .catch((e) => { setDevices(null); setError(message(e)); });
    devicesApi.ownerKeys()
      .then((a) => {
        setOwnerKeys((a.keys ?? []).filter((k) => k.device === "mac-owner-check" || k.device === "windows-hello"));
        setOwnerWeaker(a.ownerCheck?.weaker === true);
        setBindDue(a.bindDue === true);
      })
      .catch(() => { setOwnerKeys([]); setOwnerWeaker(false); setBindDue(false); });
    devicesApi.pending()
      .then((answer) => setPending(answer.open ? answer.pending : null))
      .catch(() => setPending(null));
  };

  const confirmKey = async () => {
    setBusy(true);
    setBindNote(null);
    const problem = await confirmOwnerKey();
    setBindNote(problem);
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
    setError(null);
    try {
      await work();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
      load();
    }
  };

  const confirmAdd = (pin?: string, proof?: OwnerProof) => run(async () => {
    setListenOff(false);
    setNotice(null);
    try {
      const made = await devicesApi.joinCreate(pin, proof);
      baseline.current = new Set((devices ?? []).map((d) => d.id));
      setJoinCmd(made);
      setCopied(false);
      setGate(false);
      setProblem(null);
    } catch (e) {
      const owner = ownerProblem(e);
      if (owner) { setProblem(owner); return; }
      setGate(false);
      if (!isListenOff(e)) throw e;
      setListenOff(true);
    }
  });

  const startAdd = () => {
    setProblem(null);
    setGate(true);
    if (!onMac) return;
    const turn = ++touchTurn.current;
    setWaiting(true);
    void touchIdProof("join").then((proof) => {
      if (turn !== touchTurn.current) return;
      setWaiting(false);
      if (typeof proof === "string") setProblem(proof);
      else void confirmAdd(undefined, proof);
    });
  };
  const useTypedPin = () => { touchTurn.current++; setWaiting(false); };

  const cancelAdd = () => run(async () => {
    await devicesApi.joinCancel();
    setJoinCmd(null);
  });

  const copyCommand = () => {
    if (!joinCmd) return;
    void navigator.clipboard.writeText(joinCmd.command).then(() => setCopied(true)).catch(() => setCopied(false));
  };

  const joinPasted = () => run(async () => {
    const text = pasted.trim().replace(/^pulse device join\s+/, "");
    setNotice(null);
    const joined = await devicesApi.joinWith(text);
    setPasted("");
    setNotice(s.joined(joined.hostName));
  });

  useEffect(() => {
    if (!joinCmd || !devices) return;
    const fresh = devices.find((d) => !d.revoked && !baseline.current.has(d.id));
    if (fresh) {
      setNotice(s.deviceJoined(fresh.name));
      setJoinCmd(null);
    } else if (now >= joinCmd.expiresAtMs) {
      setNotice(s.joinExpired);
      setJoinCmd(null);
    }
  }, [devices, joinCmd, now]);

  const turnOnListen = () => run(async () => {
    await setSetting("deviceLinkListen", true);
    setListenOff(false);
    setNotice(s.listenOnAddAgain);
  });

  const ownerRun = async (
    title: string,
    op: "join" | "approve",
    pairingId: string | null,
    call: (pin?: string, proof?: OwnerProof) => Promise<unknown>,
    pinOnlyAsked = false,
  ) => {
    const pinOnly = pinOnlyAsked || ownerCheck() === "pin";
    const attempt = (pin?: string, proof?: OwnerProof) => run(async () => {
      try {
        await call(pin, proof);
        setOwnerGate(null);
        setOwnerNote(null);
      } catch (e) {
        const owner = ownerProblem(e);
        if (owner) {
          setOwnerGate({ title, submit: (typed) => void attempt(typed) });
          setOwnerNote(owner);
          return;
        }
        setOwnerGate(null);
        throw e;
      }
    });
    setOwnerNote(null);
    if (onMac && !pinOnly) {
      setOwnerGate({ title, submit: (typed) => void attempt(typed) });
      const turn = ++ownerTurn.current;
      setOwnerWaiting(true);
      const proof = await touchIdProof(op, pairingId);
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
    ownerRun(s.approveThisDevice, "approve", p.pairingId, (pin, proof) => devicesApi.pairApprove(p.pairingId, pin, proof));

  const setAdmit = (d: DeviceView, allowed: boolean) =>
    ownerRun(allowed ? s.letAddDevices(d.name) : s.stopAddDevices(d.name), "join", null,
      (pin, proof) => devicesApi.admitSet(d.id, allowed, pin, proof));

  const reject = (p: PendingPairing) => run(async () => {
    await devicesApi.pairReject(p.pairingId);
  });

  const confirmRevoke = () => {
    const target = revoking;
    setRevoking(null);
    if (!target) return;
    if (editing === target.id) setEditing(null);
    void run(() => devicesApi.revoke(target.id));
  };

  const selected = devices?.find((d) => d.id === editing && !d.revoked) ?? null;

  const linkable = (devices ?? []).filter((d) => !d.revoked).map((d) => ({ id: d.id, name: d.name }));

  return (
    <SettingsSearchSection headingLevel={3} passthroughWhenInactive openLabel={openSectionLabel} className="ck-search-section" id="devices" title={s.title} onOpen={onOpen}>
      {error && <div className="error" role="alert">{error}</div>}

      {pending && (
        <PendingCard s={s} pending={pending} now={now} busy={busy} onApprove={() => void approve(pending)} onReject={() => void reject(pending)} />
      )}

      {ownerGate && (
        <OwnerPinCard title={ownerGate.title} busy={busy} problem={ownerNote} waiting={ownerWaiting} onSubmit={ownerGate.submit}
          onCancel={() => { if (ownerWaiting) ownerPinInstead(); else { ownerTurn.current++; setOwnerGate(null); setOwnerNote(null); } }} />
      )}

      {gate && <OwnerPinCard title={s.addDevice} busy={busy} problem={problem} waiting={waiting} onSubmit={(pin) => void confirmAdd(pin)} onCancel={() => (waiting ? useTypedPin() : setGate(false))} />}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={cn.group} rowsClassName={cn.rows} title={s.addDevice}>
        <SettingRow className="ck-set"
          label={s.addDevice}
          description={s.addDeviceDescription}
        >
          <Button size="sm" variant="secondary" disabled={busy || joinCmd !== null} onClick={startAdd}>{s.addDevice}</Button>
        </SettingRow>
        {listenOff && (
          <SettingRow className="ck-set" label={s.listenOff}>
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => void turnOnListen()}>{s.turnOnListen}</Button>
          </SettingRow>
        )}
        {notice && <div className="ck-set ck-sub" role="status">{notice}</div>}
        {joinCmd && (
          <div className="ck-set" style={{ alignItems: "flex-start" }}>
            <div className="ck-text">
              <strong>{s.runOnAddedComputer}</strong>
              <div><code style={{ overflowWrap: "anywhere", userSelect: "all" }}>{joinCmd.command}</code></div>
              <div className="ck-sub">
                {s.joinCommandNote(now >= joinCmd.expiresAtMs ? "" : ` ${s.countdownLeft(countdown(joinCmd.expiresAtMs, now))}`)}
              </div>
              <div className="ck-line" style={{ marginTop: 8 }}>
                <Button size="sm" variant="primary" disabled={busy} onClick={copyCommand}>{copied ? s.copied : s.copy}</Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => void cancelAdd()}>{s.cancel}</Button>
              </div>
            </div>
          </div>
        )}
      </SettingsGroup>

      <SettingsGroup hideWhenEmpty headingLevel={2} className={cn.group} rowsClassName={cn.rows} title={s.joinDevice}>
        <SettingRow className="ck-set"
          label={s.joinDevice}
          description={s.joinDeviceDescription}
        >
          <div className="ck-set ck-stack">
            <input className="ck-input" aria-label={s.joinCommandLabel} autoComplete="off" spellCheck={false} value={pasted}
              placeholder={s.joinPlaceholder} onChange={(e) => setPasted(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter" && pasted.trim() !== "") void joinPasted(); }} />
            <Button size="sm" variant="secondary" disabled={busy || pasted.trim() === ""} onClick={() => void joinPasted()}>{s.join}</Button>
          </div>
        </SettingRow>
      </SettingsGroup>

      <PhonePairing pairingOpen={pending !== null} busy={busy} run={run} setSetting={setSetting} {...phonePairing} />

      <SettingsGroup hideWhenEmpty headingLevel={2} className={cn.group} rowsClassName={cn.rows} title={s.pairedDevices}>
        {devices === null && !error && <div className="ck-set ck-sub" role="status">{s.readingPaired}</div>}
        {devices?.length === 0 && (
          <SettingRow className="ck-set" label={s.noPairedDevices} description={s.pairToSeeHere}>{null}</SettingRow>
        )}
        {devices?.map((d) => (
          <SettingRow className="ck-set"
            key={d.id}
            label={d.name}
            description={s.deviceDetail(platformName(s, d.platform), d.id, d.fingerprint ?? s.fingerprintNotReported, grantsSummary(s, d))}
          >
            <div className="ck-line">
              <Badge tone={d.revoked ? "warn" : "ok"}>
                {d.revoked ? s.revoked : d.linkUp === null ? s.active : d.linkUp ? s.linkUp : s.linkDown}
              </Badge>
              {!d.revoked && d.admit && <Badge tone="ok">{s.canAddDevices}</Badge>}
              {!d.revoked && /^(mac|macos|windows)$/.test(d.platform) && (
                <Toggle checked={d.admit} label={s.canAddDevices}
                  onChange={(on: boolean) => void setAdmit(d, on)} />
              )}
              {!d.revoked && (
                <Button size="sm" variant="secondary" disabled={busy} onClick={() => setEditing(editing === d.id ? null : d.id)}>
                  {editing === d.id ? s.closeGrants : s.grants}
                </Button>
              )}
              {!d.revoked && (
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRevoking(d)}>{s.revoke}</Button>
              )}
            </div>
          </SettingRow>
        ))}
      </SettingsGroup>

      {guests ?? <GuestsGroup busy={busy} run={run} />}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={cn.group} rowsClassName={cn.rows} title={s.ownerCheckKeys}>
        {ownerKeys.map((k) => (
          <SettingRow className="ck-set" key={k.keyId}
            label={k.device === "windows-hello" ? s.windowsHelloKey : s.touchIdKey}
            description={bindNote && k.bound === false ? bindNote : s.ownerKeyDescription(k.keyId)}>
            {k.bound === false && (
              <Button size="sm" variant="secondary" disabled={busy} onClick={() => void confirmKey()}>{s.confirmOwnerKey}</Button>
            )}
            <Button size="sm" variant="ghost" disabled={busy}
              onClick={() => void ownerRun(s.removeOwnerKey, "join", null, (pin) => devicesApi.ownerKeyRevoke(k.keyId, pin ?? ""), true)}>
              {s.remove}
            </Button>
          </SettingRow>
        ))}
        {ownerWeaker && ownerKeys.length > 0 && (
          <SettingRow className="ck-set" label={s.weakerProtection}
            description={s.weakerDescription}>
            <Badge tone="warn">{s.weaker}</Badge>
          </SettingRow>
        )}
      </SettingsGroup>

      {browserOn && (browserLogins ? browserLogins(linkable) : <BrowserLogins devices={linkable} />)}

      {selected && (
        <GrantsEditor s={s} cn={cn} key={selected.id} device={selected} busy={busy} run={run} onDone={() => setEditing(null)} />
      )}

      {revoking && (
        <ConfirmDialog
          danger
          title={s.revokeTitle(revoking.name)}
          description={s.revokeDescription}
          confirmLabel={s.revoke}
          onConfirm={confirmRevoke}
          onCancel={() => setRevoking(null)}
        />
      )}
    </SettingsSearchSection>
  );
}

function PendingCard({ pending, now, busy, onApprove, onReject, s }: {
  pending: PendingPairing;
  now: number;
  busy: boolean;
  onApprove: () => void;
  onReject: () => void;
  s: DevicesStrings;
}) {
  const left = pending.expiresAtMs ? countdown(pending.expiresAtMs, now) : null;
  const codeStage = pending.stage === "code";
  return (
    <div className="ck-card" role="group" aria-label={s.pairingRequest} style={{ marginBottom: 12 }}>
      <div className="ck-set">
        <div className="ck-text">
          <strong>{codeStage ? s.pairingCode : s.approveQuestion}</strong>
          <div className="ck-sub">
            {codeStage
              ? s.typeCodeOther
              : s.approveOnlyIfMatch}
          </div>
        </div>
      </div>
      <div className="ck-set">
        <div className="ck-text">
          <div className="ck-sub">{s.codeLabel}</div>
          <strong style={{ fontSize: 28, letterSpacing: 2, fontVariantNumeric: "tabular-nums" }}>{formatCode(pending.code)}</strong>
        </div>
      </div>
      {!codeStage && (
        <>
          <ApprovalDetail label={s.nameChosenByOther} value={pending.deviceName || s.unnamedDevice} />
          <ApprovalDetail label={s.platformLabel} value={platformName(s, pending.platform)} />
          <ApprovalDetail label={s.deviceIdLabel} value={pending.deviceId} />
          <ApprovalDetail label={s.keyFingerprintLabel} value={pending.keyFingerprint} />
        </>
      )}
      <div className="ck-set">
        <div className="ck-line">
          {!codeStage && <Button size="sm" variant="primary" disabled={busy} onClick={onApprove}>{s.approve}</Button>}
          <Button size="sm" variant="secondary" disabled={busy} onClick={onReject}>{s.reject}</Button>
          {left && <span className="ck-sub">{left === "expired" ? s.codeExpired : s.expiresIn(left)}</span>}
        </div>
      </div>
    </div>
  );
}

function ApprovalDetail({ label, value }: { label: string; value: string }) {
  return (
    <div className="ck-set">
      <div className="ck-text">
        <div className="ck-sub">{label}</div>
        <span style={{ overflowWrap: "anywhere" }}>{value}</span>
      </div>
    </div>
  );
}

function GrantsEditor({ device, busy, run, onDone, s, cn }: {
  device: DeviceView;
  busy: boolean;
  run: (work: () => Promise<unknown>) => Promise<void>;
  onDone: () => void;
  s: DevicesStrings;
  cn: { group: string; rows: string };
}) {
  const texts = grantText(s);
  const expiries = expiryOptions(s);
  const [draft, setDraft] = useState<DeviceGrantClass[]>(() =>
    DEVICE_GRANT_CLASSES.filter((c) => device.grants.includes(c)));
  const [expiry, setExpiry] = useState(0);

  const save = () => run(async () => {
    const ms = expiries[expiry].ms;
    await devicesApi.grantsSet(
      device.id,
      device.revision,
      DEVICE_GRANT_CLASSES.filter((c) => draft.includes(c)),
      ms === null ? null : Date.now() + ms,
    );
    onDone();
  });

  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={cn.group} rowsClassName={cn.rows} title={s.grantsFor(device.name)}>
      {DEVICE_GRANT_CLASSES.map((c) => (
        <SettingRow className="ck-set" key={c} label={texts[c].title} description={texts[c].note}>
          <Toggle
            checked={draft.includes(c)}
            label={s.grantForDevice(texts[c].title, device.name)}
            onChange={(on: boolean) => setDraft((cur) => on ? [...cur, c] : cur.filter((x) => x !== c))}
          />
        </SettingRow>
      ))}
      <SettingRow className="ck-set"
        label={s.expires}
        description={device.expiresAtMs
          ? s.currentlyEnds(clock(device.expiresAtMs))
          : s.expiryDefault}
      >
        <Select label={s.grantExpiryFor(device.name)} value={String(expiry)}
          onChange={(v) => setExpiry(Number(v))}
          options={expiries.map((o, i) => ({ value: String(i), label: o.label }))} />
      </SettingRow>
      <SettingRow className="ck-set" label={s.saveGrants} description={s.saveGrantsDescription}>
        <div className="ck-line">
          <Button size="sm" variant="primary" disabled={busy} onClick={() => void save()}>{s.saveGrants}</Button>
          <Button size="sm" variant="ghost" disabled={busy} onClick={onDone}>{s.cancel}</Button>
        </div>
      </SettingRow>
    </SettingsGroup>
  );
}
