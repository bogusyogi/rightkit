import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Badge, Button, Select } from "@rightkit/react-shell/react";
import { devicesApi, isListenOff, LISTEN_OFF_SENTENCE, setNotchSetting, type OwnerProof, type PairingStarted, type PhoneAccess, type PhoneAccessResult, type PhoneAsk, type PhoneReadMode, type PhoneSendMode } from "../api.js";
import { qrMatrix, qrSvgPath } from "@rightkit/platform-ui/qr";
import { secondsLeft } from "@rightkit/platform-ui/countdown";
import { hostAppName } from "../../appName.js";
import { clearVisibleInterval, visibleInterval } from "@rightkit/system-ui/visible";
import { SettingRow, SettingsGroup } from "@rightkit/settings-ui/core";
import { OwnerPinCard, onMac, ownerProblem, touchIdProof } from "./OwnerPin.js";

/** Devices > Pair a phone: the QR a phone scans, per-phone read and send modes, and held sends.
 *  The QR holds only public data (`docs/mesh-phone.md`); trust comes from the code and the Approve card. */

/**
 * Every user-visible string of the view. A host passes its own catalog section (any subset);
 * missing keys fall back to the English defaults, which read the product name from `hostAppName()`.
 */
export interface PhonePairingStrings {
  codeTooLong: string;
  qrAria: string;
  phoneSendWaiting: string;
  wantsToSend: (device: string, chat: string) => string;
  answerWithin: (secs: number) => string;
  timedOut: string;
  approve: string;
  deny: string;
  pairPhone: string;
  pairedPhones: string;
  pairDescription: string;
  listenOff: string;
  turnOnListen: string;
  noEndpoint: string;
  scanTitle: string;
  scanInstructions: (time: string) => string;
  noRelay: string;
  cancelPairing: string;
  phonesOff: string;
  phoneDefaults: (read: string, send: string) => string;
  policyUnreadable: (error: string) => string;
  read: string;
  send: string;
  adminApprovals: string;
  readAccessFor: (name: string) => string;
  sendAccessFor: (name: string) => string;
  adminApprovalsFor: (name: string) => string;
  allow: string;
  askMe: string;
  off: string;
  on: string;
  revokeQuestion: string;
  approvalsStillWork: string;
  thisComputer: string;
}

export function defaultPhonePairingStrings(app: string = hostAppName()): PhonePairingStrings {
  return {
    codeTooLong: "The pairing code is too long to draw.",
    qrAria: "Pairing QR code",
    phoneSendWaiting: "Phone send waiting",
    wantsToSend: (device, chat) => `${device} wants to send to ${chat}`,
    answerWithin: (secs) => `Answer within ${secs} s, or it is refused.`,
    timedOut: "Timed out.",
    approve: "Approve",
    deny: "Deny",
    pairPhone: "Pair a phone",
    pairedPhones: "Paired phones",
    pairDescription: `Asks for your ${app} PIN here, then shows a QR code for the ${app} app on your iPhone. The QR holds a single-use secret that works for ten minutes: scanning it is the phone's whole proof, with no code to type and nothing asked on the phone. Older app builds still show an 8-digit code for your Approve.`,
    listenOff: LISTEN_OFF_SENTENCE,
    turnOnListen: "Turn on Accept device links",
    noEndpoint: "The engine did not report this computer's endpoint, so no QR can be drawn.",
    scanTitle: `Scan with the ${app} app`,
    scanInstructions: (time) => `Open ${app} on your iPhone, choose Add a computer and scan this. The pairing ends at ${time}. Anyone holding this QR can join until then, so keep the screen to yourself.`,
    noRelay: "No relay is set, so the phone must be on the same network.",
    cancelPairing: "Cancel pairing",
    phonesOff: "Phones are switched off (Let paired phones read and message my chats): every request is refused.",
    phoneDefaults: (read, send) => `Read lets it list and read your chats. Send lets it message them. New phones start at read ${read}, send ${send}.`,
    policyUnreadable: (error) => `Policy unreadable (${error})`,
    read: "Read",
    send: "Send",
    adminApprovals: "Admin approvals",
    readAccessFor: (name) => `Read access for ${name}`,
    sendAccessFor: (name) => `Send access for ${name}`,
    adminApprovalsFor: (name) => `Admin approvals for ${name}`,
    allow: "Allow",
    askMe: "Ask me",
    off: "Off",
    on: "On",
    revokeQuestion: "Revoke this phone's approvals?",
    approvalsStillWork: "Approvals still work until revoked.",
    thisComputer: "This computer",
  };
}

/** Class names on the view's groups and rows; each replaces the default named beside it. */
export interface PhonePairingClassNames {
  /** Each settings group (default `ck-sgroup`). */
  group?: string;
  /** The rows box inside a group (default `ck-card`). */
  rows?: string;
  /** Every row (default `ck-set`). */
  row?: string;
}

const ASK_WINDOW_MS = 60_000;
const POLL_MS = 2000;

const message = (e: unknown): string => (typeof e === "string" ? e : e instanceof Error ? e.message : String(e));

/** The pairing URI of docs/mesh-phone.md. */
export function pairingUri(started: PairingStarted, computer: string): string | null {
  if (!started.endpointId) return null;
  const parts = [
    "v=1",
    `e=${started.endpointId}`,
    `p=${started.pairingId}`,
    `x=${started.expiresAtMs}`,
  ];
  if (started.relayUrl) parts.push(`r=${encodeURIComponent(started.relayUrl)}`);
  // Direct addresses on this network (a phone cannot use mDNS without Apple's multicast entitlement).
  if (started.addrs?.length) parts.push(`a=${encodeURIComponent(started.addrs.join(","))}`);
  // The single-use secret: a phone that proves it joins with this one scan and no typed code.
  if (started.secret) parts.push(`s=${started.secret}`);
  parts.push(`n=${encodeURIComponent(computer)}`);
  return `pulse://pair?${parts.join("&")}`;
}

function QrCode({ text, s }: { text: string; s: PhonePairingStrings }) {
  const drawn = useMemo(() => {
    try { return qrSvgPath(qrMatrix(text)); } catch { return null; }
  }, [text]);
  if (!drawn) return <div className="error" role="alert">{s.codeTooLong}</div>;
  return (
    <svg role="img" aria-label={s.qrAria} viewBox={`0 0 ${drawn.size} ${drawn.size}`} width={224} height={224}
      shapeRendering="crispEdges" style={{ background: "#fff", borderRadius: 8 }}>
      <path d={drawn.path} fill="#000" />
    </svg>
  );
}

export interface PhonePairingProps {
  /** True while the page shows the approval card (a phone has joined). */
  pairingOpen: boolean;
  busy: boolean;
  run: (work: () => Promise<unknown>) => Promise<void>;
  strings?: Partial<PhonePairingStrings>;
  classNames?: PhonePairingClassNames;
  /** Saves a notch setting (here, turning on Accept device links); a host whose save reports refusals passes its own. */
  setSetting?: (key: string, value: unknown) => Promise<unknown>;
  /** Host content shown after the paired phones, for example its own push-key group. */
  children?: ReactNode;
}

export function PhonePairing({ pairingOpen, busy, run, strings, classNames, setSetting = setNotchSetting, children }: PhonePairingProps) {
  const s = useMemo(() => ({ ...defaultPhonePairingStrings(), ...strings }), [strings]);
  const cn = { group: classNames?.group ?? "ck-sgroup", rows: classNames?.rows ?? "ck-card", row: classNames?.row ?? "ck-set" };
  const [started, setStarted] = useState<PairingStarted | null>(null);
  const [computer, setComputer] = useState<string | null>(null);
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
    void devicesApi.computerName().then((n) => n && setComputer(n)).catch(() => undefined);
  }, []);

  useEffect(() => {
    const load = () => {
      devicesApi.phoneAccess().then(setAccess).catch(() => setAccess(null));
      devicesApi.phoneAsks().then((a) => setAsks(a.asks ?? [])).catch(() => setAsks([]));
      setNow(Date.now());
    };
    load();
    const timer = visibleInterval(load, POLL_MS);
    return () => clearVisibleInterval(timer);
  }, []);

  // The QR goes away once the phone joined (the approval card takes over) or the pairing expired.
  useEffect(() => {
    if (started && (now >= started.expiresAtMs || pairingOpen)) setStarted(null);
  }, [now, started, pairingOpen]);

  const uri = started ? pairingUri(started, computer ?? s.thisComputer) : null;

  /** The owner check first (the the host app PIN, checked by the engine), then the QR. */
  const confirm = (pin?: string, proof?: OwnerProof) => run(async () => {
    setError(null);
    setListenOff(false);
    try {
      setStarted(await devicesApi.pairStart(pin, proof));
      setGate(false);
      setProblem(null);
    } catch (e) {
      const owner = ownerProblem(e);
      if (owner) { setProblem(owner); return; }
      setGate(false);
      if (isListenOff(e)) setListenOff(true);
      else setError(message(e));
    }
  });

  /** On a Mac the owner check is Touch ID, asked of the notch; the PIN card is the fallback. */
  const startPair = () => {
    setProblem(null);
    setGate(true);
    if (!onMac) return;
    const turn = ++touchTurn.current;
    setWaiting(true);
    void touchIdProof("join").then((proof) => {
      if (turn !== touchTurn.current) return;
      setWaiting(false);
      if (typeof proof === "string") setProblem(proof);
      else void confirm(undefined, proof);
    });
  };
  const useTypedPin = () => { touchTurn.current++; setWaiting(false); };

  const cancel = () => run(async () => {
    if (!started) return;
    await devicesApi.pairReject(started.pairingId);
    setStarted(null);
  });

  const turnOn = () => run(async () => {
    await setSetting("deviceLinkListen", true);
    setListenOff(false);
  });

  const setMode = (p: PhoneAccess, change: { read?: PhoneReadMode; send?: PhoneSendMode }) =>
    run(async () => {
      await devicesApi.phoneAccessSet(p.deviceId, change);
      setAccess(await devicesApi.phoneAccess());
    });

  const setAdmin = (p: PhoneAccess, allow: boolean) =>
    run(async () => {
      setAdminNote(null);
      try {
        await devicesApi.phoneAdminSet(p.deviceId, allow);
        setRevoking(null);
      } catch (e) {
        // Cancelled or failed: the switch stays on, and approvals still work until revoked.
        setRevoking(null);
        setAdminNote(message(e));
      }
      setAccess(await devicesApi.phoneAccess());
    });

  const answer = (ask: PhoneAsk, allow: boolean) => run(async () => {
    await devicesApi.phoneAnswer(ask.askId, allow);
    setAsks((cur) => cur.filter((a) => a.askId !== ask.askId));
  });

  return (
    <>
      {asks.map((ask) => {
        const left = secondsLeft(ask.createdAtMs + ASK_WINDOW_MS, now);
        return (
          <div className="ck-card" role="group" aria-label={s.phoneSendWaiting} key={ask.askId} style={{ marginBottom: 12 }}>
            <div className="ck-set">
              <div className="ck-text">
                <strong>{s.wantsToSend(ask.deviceName, ask.chatName || ask.chat)}</strong>
                <div className="ck-sub" style={{ overflowWrap: "anywhere" }}>{ask.preview}</div>
                <div className="ck-sub">{left > 0 ? s.answerWithin(left) : s.timedOut}</div>
              </div>
            </div>
            <div className="ck-set">
              <div className="ck-line">
                <Button size="sm" variant="primary" disabled={busy || left === 0} onClick={() => void answer(ask, true)}>{s.approve}</Button>
                <Button size="sm" variant="secondary" disabled={busy} onClick={() => void answer(ask, false)}>{s.deny}</Button>
              </div>
            </div>
          </div>
        );
      })}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={cn.group} rowsClassName={cn.rows} title={s.pairPhone}>
        {error && <div className="error" role="alert">{error}</div>}
        <SettingRow className={cn.row} label={s.pairPhone} description={s.pairDescription}>
          <Button size="sm" variant="secondary" disabled={busy || started !== null || pairingOpen} onClick={startPair}>{s.pairPhone}</Button>
        </SettingRow>
        {gate && <OwnerPinCard title={s.pairPhone} busy={busy} problem={problem} waiting={waiting} onSubmit={(pin) => void confirm(pin)} onCancel={() => (waiting ? useTypedPin() : setGate(false))} />}
        {listenOff && (
          <SettingRow className={cn.row} label={s.listenOff}>
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => void turnOn()}>{s.turnOnListen}</Button>
          </SettingRow>
        )}
        {started && !pairingOpen && (
          <div className={cn.row} style={{ alignItems: "flex-start", gap: 16 }}>
            {uri ? <QrCode text={uri} s={s} /> : <div className="error" role="alert">{s.noEndpoint}</div>}
            <div className="ck-text">
              <strong>{s.scanTitle}</strong>
              <div className="ck-sub">
                {s.scanInstructions(new Date(started.expiresAtMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }))}
              </div>
              {!started.relayUrl && <div className="ck-sub">{s.noRelay}</div>}
              <div className="ck-line" style={{ marginTop: 8 }}>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => void cancel()}>{s.cancelPairing}</Button>
              </div>
            </div>
          </div>
        )}
      </SettingsGroup>

      {access && access.phones.length > 0 && (
        <SettingsGroup hideWhenEmpty headingLevel={2} className={cn.group} rowsClassName={cn.rows} title={s.pairedPhones}>
          {!access.enabled && (
            <div className="ck-set ck-sub" role="status">{s.phonesOff}</div>
          )}
          {access.phones.map((p) => (
            <SettingRow className={cn.row} key={p.deviceId} label={p.name}
              description={s.phoneDefaults(access.defaults.read, access.defaults.send)}>
              {p.error ? (
                <Badge tone="warn">{s.policyUnreadable(p.error)}</Badge>
              ) : (
                <div className="ck-line">
                  <label className="ck-sub">{s.read}{" "}
                    <Select label={s.readAccessFor(p.name)} value={p.read ?? "allow"} disabled={busy}
                      onChange={(v) => void setMode(p, { read: v as PhoneReadMode })}
                      options={[{ value: "allow", label: s.allow }, { value: "deny", label: s.deny }]} />
                  </label>
                  <label className="ck-sub">{s.send}{" "}
                    <Select label={s.sendAccessFor(p.name)} value={p.send ?? "ask"} disabled={busy}
                      onChange={(v) => void setMode(p, { send: v as PhoneSendMode })}
                      options={[{ value: "allow", label: s.allow }, { value: "ask", label: s.askMe }, { value: "deny", label: s.deny }]} />
                  </label>
                  <label className="ck-sub">{s.adminApprovals}{" "}
                    <Select label={s.adminApprovalsFor(p.name)} value={p.admin ? "on" : "off"} disabled={busy}
                      onChange={(v) => (v === "on" ? void setAdmin(p, true) : setRevoking(p.deviceId))}
                      options={[{ value: "off", label: s.off }, { value: "on", label: s.on }]} />
                  </label>
                  {revoking === p.deviceId && (
                    <div className="ck-line" role="alertdialog" aria-label={s.revokeQuestion}>
                      <strong>{s.revokeQuestion}</strong>
                      <Button disabled={busy} onClick={() => void setAdmin(p, false)}>{s.approve}</Button>
                      <Button disabled={busy} onClick={() => { setRevoking(null); setAdminNote(s.approvalsStillWork); }}>{s.deny}</Button>
                    </div>
                  )}
                  {adminNote && <div className="ck-sub" role="status">{adminNote}</div>}
                </div>
              )}
            </SettingRow>
          ))}
        </SettingsGroup>
      )}
      {children}
    </>
  );
}
