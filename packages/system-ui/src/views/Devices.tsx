// The paired-devices page: add a device or join one, approve a pairing request behind the owner's proof, let a device
// add others, allow or revoke its access, remove owner keys and peer-run grants. The host owns the commands, the
// owner proof and its card, the other groups on the page, the platform rules and every word.
import { useEffect, useRef, useState, type ComponentType, type ReactNode } from "react";
import { Badge, Button, ConfirmDialog, SegmentedControl, Toggle } from "@rightkit/react-shell/react";
import { formatCountdown, secondsLeft } from "@rightkit/platform-ui/countdown";
import { errText, SettingRow, SettingsGroup, SettingsSearchSection } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";

export const DEVICE_GRANT_CLASSES = ["reversible", "irreversible-destruction", "spend", "publication"] as const;
export type DeviceGrantClass = (typeof DEVICE_GRANT_CLASSES)[number];

export interface DeviceRecord {
  deviceId: string;
  name: string;
  platform: string;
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

export interface OwnerProof {
  challenge: string;
  sig: unknown;
}

export interface PeerRunGrant {
  deviceId: string;
  name: string;
  allowedRepos: string[];
  sinceSecs: number;
}

export interface OwnerKey {
  keyId: string;
  device: string;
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

export interface OwnerCardProps {
  title: string;
  busy: boolean;
  problem: string | null;
  waiting?: boolean;
  via?: string;
  note?: string;
  pinSet?: boolean | null;
  onRetry?: () => void;
  onSetPin?: (pin: string) => void;
  onSubmit: (pin: string) => void;
  onCancel: () => void;
}

export interface MeshNode {
  id: string;
  name: string;
  platform: string;
  status: string;
  up: boolean;
}

export type DevicesRun = (work: () => Promise<unknown>) => Promise<void>;

export interface DevicesLabels {
  accessFor: (name: string) => string;
  accessNote: string;
  active: string;
  addDevice: string;
  allow: string;
  approve: string;
  approveOnlyIfMatch: string;
  approveQuestion: string;
  approveThisDevice: string;
  canAddDevices: string;
  cancel: string;
  codeExpired: string;
  codeLabel: string;
  confirmOwnerKey: string;
  copied: string;
  copy: string;
  countdownLeft: (time: string) => string;
  deviceDetail: (platform: string, id: string, key: string, grants: string) => string;
  deviceIdLabel: string;
  deviceJoined: (name: string) => string;
  dontAllow: string;
  expiresIn: (left: string) => string;
  fingerprintNotReported: string;
  grantsUntil: (text: string, time: string) => string;
  join: string;
  joinCommandLabel: string;
  joinCommandNote: (countdownSuffix: string) => string;
  joinDevice: string;
  joinDeviceDescription: string;
  joinExpired: string;
  joinPlaceholder: string;
  joined: (host: string) => string;
  keyFingerprintLabel: string;
  letAddDevices: (name: string) => string;
  linkDown: string;
  linkUp: string;
  listenOff: string;
  listenOnAddAgain: string;
  nameChosenByOther: string;
  noGrants: string;
  noPairedDevices: string;
  ownerCheckKeys: string;
  ownerKeyDescription: (keyId: string) => string;
  pairToSeeHere: string;
  pairedDevices: string;
  pairingCode: string;
  pairingRequest: string;
  peerRunNote: (repos: string, since: string) => string;
  peerRunRevoke: string;
  peerRunTitle: string;
  permanentDeletionTitle: string;
  platformIos: string;
  platformLabel: string;
  platformLinux: string;
  platformMac: string;
  platformNotReported: string;
  platformWindows: string;
  publishingTitle: string;
  readingPaired: string;
  reject: string;
  remove: string;
  removeOwnerKey: string;
  reversibleTitle: string;
  revoke: string;
  revokeDescription: string;
  revokeTitle: (name: string) => string;
  revoked: string;
  runOnAddedComputer: string;
  spendingTitle: string;
  stopAddDevices: (name: string) => string;
  title: string;
  touchIdKey: string;
  turnOnListen: string;
  typeCodeOther: string;
  unnamedDevice: string;
  weaker: string;
  weakerDescription: string;
  weakerProtection: string;
  windowsHelloKey: string;
}

export interface DevicesClassNames {
  section?: string;
  group?: string;
  rows?: string;
  row?: string;
  stack?: string;
  note?: string;
  foot?: string;
  text?: string;
  sub?: string;
  line?: string;
  input?: string;
  error?: string;
}

export interface DevicesViewProps {
  onOpen: (id: string) => void;
  openLabel: (title: string) => string;
  browserOn?: boolean;
  client: DevicesClient;
  owner: DevicesOwner;
  OwnerCard: ComponentType<OwnerCardProps>;
  labels: DevicesLabels;
  classNames?: DevicesClassNames;
  locale: () => string | undefined;
  /** Whether a device of this platform may be allowed to add devices. */
  canAdmit: (platform: string) => boolean;
  /** The owner-key kinds listed here, and which of them is the Windows one. */
  keyKinds: readonly string[];
  windowsKeyKind: string;
  /** The token in what the user pasted. */
  joinToken: (pasted: string) => string;
  isListenOff: (error: unknown) => boolean;
  turnOnListen: () => Promise<unknown>;
  onPairingRequest: (listener: () => void) => () => void;
  mesh: (nodes: MeshNode[]) => ReactNode;
  phonePairing: (pairingOpen: boolean, busy: boolean, run: DevicesRun) => ReactNode;
  guests: (busy: boolean, run: DevicesRun) => ReactNode;
  browserLogins: (devices: { id: string; name: string }[]) => ReactNode;
}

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

const platformName = (s: DevicesLabels, p: string | null | undefined): string => {
  if (!p) return s.platformNotReported;
  const names: Record<string, string> = {
    mac: s.platformMac,
    windows: s.platformWindows,
    linux: s.platformLinux,
    ios: s.platformIos,
  };
  return names[p] ?? p;
};

const grantText = (s: DevicesLabels): Record<DeviceGrantClass, string> => ({
  reversible: s.reversibleTitle,
  "irreversible-destruction": s.permanentDeletionTitle,
  spend: s.spendingTitle,
  publication: s.publishingTitle,
});

const POLL_MS = 3000;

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

function countdown(ms: number, now: number): string {
  const left = secondsLeft(ms, now);
  return left === 0 ? "expired" : formatCountdown(left);
}

const isAllowed = (d: DeviceView) => d.grants.includes("reversible") && (d.expiresAtMs === null || d.expiresAtMs > Date.now());

function grantsSummary(s: DevicesLabels, d: DeviceView, locale: string | undefined): string {
  if (d.grants.length === 0) return s.noGrants;
  const texts = grantText(s);
  const names = DEVICE_GRANT_CLASSES.filter((c) => d.grants.includes(c)).map((c) => texts[c].toLowerCase());
  const text = names.join(", ");
  return d.expiresAtMs ? s.grantsUntil(text, clock(d.expiresAtMs, locale)) : text;
}

export function DevicesView({ onOpen, openLabel, browserOn = false, client, owner, OwnerCard, labels: t, classNames: c = {}, locale, canAdmit, windowsKeyKind, keyKinds, joinToken, isListenOff, turnOnListen: listenOnSwitch, onPairingRequest, mesh, phonePairing, guests, browserLogins }: DevicesViewProps) {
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
    const problem = await owner.confirmKey();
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
      setError(errText(e));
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

  const turnOnListen = () => run(async () => {
    await listenOnSwitch();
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

  return (
    <SettingsSearchSection headingLevel={3} passthroughWhenInactive openLabel={openLabel} className={c.section} id="devices" title={t.title} onOpen={onOpen}>
      {error && <div className={c.error} role="alert">{error}</div>}

      {pending && (
        <PendingCard pending={pending} now={now} busy={busy} labels={t} c={c} onApprove={() => void approve(pending)} onReject={() => void reject(pending)} />
      )}

      {ownerGate && (
        <OwnerCard title={ownerGate.title} busy={busy} problem={ownerNote} waiting={ownerWaiting} onSubmit={ownerGate.submit}
          onCancel={() => { if (ownerWaiting) ownerPinInstead(); else { ownerTurn.current++; setOwnerGate(null); setOwnerNote(null); } }} />
      )}

      {gate && <OwnerCard title={t.addDevice} busy={busy} problem={problem} waiting={waiting} onSubmit={(pin) => void confirmAdd(pin)} onCancel={() => (waiting ? useTypedPin() : setGate(false))} />}

      {devices !== null && devices.some((d) => !d.revoked) && mesh(devices.filter((d) => !d.revoked).map((d) => ({
        id: d.id,
        name: d.name,
        platform: d.platform,
        status: d.linkUp === null ? t.active : d.linkUp ? t.linkUp : t.linkDown,
        up: d.linkUp !== false,
      })))}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.addDevice}>
        {listenOff && (
          <SettingRow className={c.row} label={t.listenOff}>
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => void turnOnListen()}>{t.turnOnListen}</Button>
          </SettingRow>
        )}
        {notice && <div className={c.note} role="status">{notice}</div>}
        {joinCmd && (
          <div className={c.row} style={{ alignItems: "flex-start" }}>
            <div className={c.text}>
              <strong>{t.runOnAddedComputer}</strong>
              <div><code style={{ overflowWrap: "anywhere", userSelect: "all" }}>{joinCmd.command}</code></div>
              <div className={c.sub}>
                {t.joinCommandNote(now >= joinCmd.expiresAtMs ? "" : ` ${t.countdownLeft(countdown(joinCmd.expiresAtMs, now))}`)}
              </div>
              <div className={c.line} style={{ marginTop: 8 }}>
                <Button size="sm" variant="primary" disabled={busy} onClick={copyCommand}>{copied ? t.copied : t.copy}</Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => void cancelAdd()}>{t.cancel}</Button>
              </div>
            </div>
          </div>
        )}
      </SettingsGroup>

      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.joinDevice}>
        <SettingRow className={c.row}
          label={t.joinDevice}
          description={t.joinDeviceDescription}
        >
          <div className={c.stack}>
            <input className={c.input} aria-label={t.joinCommandLabel} autoComplete="off" spellCheck={false} value={pasted}
              placeholder={t.joinPlaceholder} onChange={(e) => setPasted(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter" && pasted.trim() !== "") void joinPasted(); }} />
            <Button size="sm" variant="secondary" disabled={busy || pasted.trim() === ""} onClick={() => void joinPasted()}>{t.join}</Button>
          </div>
        </SettingRow>
      </SettingsGroup>

      {phonePairing(pending !== null, busy, run)}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.pairedDevices}>
        {devices?.some((d) => !d.revoked) && <div className={c.foot}>{t.accessNote}</div>}
        {devices === null && !error && <div className={c.note} role="status">{t.readingPaired}</div>}
        {devices?.length === 0 && (
          <SettingRow className={c.row} label={t.noPairedDevices} description={t.pairToSeeHere}>{null}</SettingRow>
        )}
        {devices?.map((d) => (
          <SettingRow className={c.row}
            key={d.id}
            label={d.name}
            description={t.deviceDetail(platformName(t, d.platform), d.id, d.fingerprint ?? t.fingerprintNotReported, grantsSummary(t, d, locale()))}
          >
            <div className={c.line}>
              <Badge tone={d.revoked ? "warn" : "ok"}>
                {d.revoked ? t.revoked : d.linkUp === null ? t.active : d.linkUp ? t.linkUp : t.linkDown}
              </Badge>
              {!d.revoked && d.admit && <Badge tone="ok">{t.canAddDevices}</Badge>}
              {!d.revoked && canAdmit(d.platform) && (
                <Toggle checked={d.admit} label={t.canAddDevices}
                  onChange={(on: boolean) => void setAdmit(d, on)} />
              )}
              {!d.revoked && (
                <SegmentedControl
                  label={t.accessFor(d.name)}
                  value={isAllowed(d) ? "allow" : "deny"}
                  options={[{ value: "allow", label: t.allow }, { value: "deny", label: t.dontAllow }]}
                  onChange={(v) => { if (!busy) setAccess(d, v === "allow"); }}
                />
              )}
              {!d.revoked && (
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRevoking(d)}>{t.revoke}</Button>
              )}
            </div>
          </SettingRow>
        ))}
      </SettingsGroup>

      {guests(busy, run)}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.ownerCheckKeys}>
        {ownerKeys.map((k) => (
          <SettingRow className={c.row} key={k.keyId}
            label={k.device === windowsKeyKind ? t.windowsHelloKey : t.touchIdKey}
            description={bindNote && k.bound === false ? bindNote : t.ownerKeyDescription(k.keyId)}>
            {k.bound === false && (
              <Button size="sm" variant="secondary" disabled={busy} onClick={() => void confirmKey()}>{t.confirmOwnerKey}</Button>
            )}
            <Button size="sm" variant="ghost" disabled={busy}
              onClick={() => void ownerRun(t.removeOwnerKey, "join", null, (pin) => client.ownerKeyRevoke(k.keyId, pin ?? ""), true)}>
              {t.remove}
            </Button>
          </SettingRow>
        ))}
        {ownerWeaker && ownerKeys.length > 0 && (
          <SettingRow className={c.row} label={t.weakerProtection}
            description={t.weakerDescription}>
            <Badge tone="warn">{t.weaker}</Badge>
          </SettingRow>
        )}
      </SettingsGroup>

      {browserOn && browserLogins((devices ?? []).filter((d) => !d.revoked).map((d) => ({ id: d.id, name: d.name })))}

      <PeerRunGrants busy={busy} run={run} client={client} labels={t} c={c} locale={locale} />

      {revoking && (
        <ConfirmDialog
          danger
          title={t.revokeTitle(revoking.name)}
          description={t.revokeDescription}
          confirmLabel={t.revoke}
          onConfirm={confirmRevoke}
          onCancel={() => setRevoking(null)}
        />
      )}
    </SettingsSearchSection>
  );
}

function PendingCard({ pending, now, busy, onApprove, onReject, labels: t, c }: {
  pending: PendingPairing;
  now: number;
  busy: boolean;
  onApprove: () => void;
  onReject: () => void;
  labels: DevicesLabels;
  c: DevicesClassNames;
}) {
  const left = pending.expiresAtMs ? countdown(pending.expiresAtMs, now) : null;
  const codeStage = pending.stage === "code";
  return (
    <div className={c.rows} role="group" aria-label={t.pairingRequest} style={{ marginBottom: 12 }}>
      <div className={c.row}>
        <div className={c.text}>
          <strong>{codeStage ? t.pairingCode : t.approveQuestion}</strong>
          <div className={c.sub}>
            {codeStage
              ? t.typeCodeOther
              : t.approveOnlyIfMatch}
          </div>
        </div>
      </div>
      <div className={c.row}>
        <div className={c.text}>
          <div className={c.sub}>{t.codeLabel}</div>
          <strong style={{ fontSize: 28, letterSpacing: 2, fontVariantNumeric: "tabular-nums" }}>{formatCode(pending.code)}</strong>
        </div>
      </div>
      {!codeStage && (
        <>
          <ApprovalDetail c={c} label={t.nameChosenByOther} value={pending.deviceName || t.unnamedDevice} />
          <ApprovalDetail c={c} label={t.platformLabel} value={platformName(t, pending.platform)} />
          <ApprovalDetail c={c} label={t.deviceIdLabel} value={pending.deviceId} />
          <ApprovalDetail c={c} label={t.keyFingerprintLabel} value={pending.keyFingerprint} />
        </>
      )}
      <div className={c.row}>
        <div className={c.line}>
          {!codeStage && <Button size="sm" variant="primary" disabled={busy} onClick={onApprove}>{t.approve}</Button>}
          <Button size="sm" variant="secondary" disabled={busy} onClick={onReject}>{t.reject}</Button>
          {left && <span className={c.sub}>{left === "expired" ? t.codeExpired : t.expiresIn(left)}</span>}
        </div>
      </div>
    </div>
  );
}

function PeerRunGrants({ busy, run, client, labels: t, c, locale }: {
  busy: boolean;
  run: (work: () => Promise<unknown>) => Promise<void>;
  client: DevicesClient;
  labels: DevicesLabels;
  c: DevicesClassNames;
  locale: () => string | undefined;
}) {
  const [grants, setGrants] = useState<PeerRunGrant[]>([]);
  const load = () => {
    client.peerRunGrants().then((a) => setGrants(Array.isArray(a?.grants) ? a.grants : [])).catch(() => setGrants([]));
  };
  useEffect(load, []);
  if (grants.length === 0) return null;
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.peerRunTitle}>
      {grants.map((g) => (
        <SettingRow className={c.row} key={g.deviceId} label={g.name} description={t.peerRunNote(g.allowedRepos.join(", "), new Date(g.sinceSecs * 1000).toLocaleString(locale()))}>
          <Button size="sm" variant="secondary" disabled={busy}
            onClick={() => void run(async () => { await client.peerRunRevoke(g.deviceId); load(); })}>
            {t.peerRunRevoke}
          </Button>
        </SettingRow>
      ))}
    </SettingsGroup>
  );
}

function ApprovalDetail({ label, value, c }: { label: string; value: string; c: DevicesClassNames }) {
  return (
    <div className={c.row}>
      <div className={c.text}>
        <div className={c.sub}>{label}</div>
        <span style={{ overflowWrap: "anywhere" }}>{value}</span>
      </div>
    </div>
  );
}
