// Pairing a phone: the code to scan behind the owner's proof, sends waiting for an answer, and what each paired phone
// may read, send and approve. The host owns the commands, the link scheme, the owner proof and its card, and every word.
import { useEffect, useMemo, useRef, useState, type ComponentType, type ReactNode } from "react";
import { Badge, Button, Select } from "@rightkit/react-shell/react";
import { secondsLeft } from "@rightkit/platform-ui/countdown";
import { qrMatrix, qrSvgPath } from "@rightkit/platform-ui/qr";
import { errText, SettingRow, SettingsGroup } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";
import type { DevicesOwner, DevicesRun, OwnerCardProps, OwnerProof } from "./Devices.js";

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
  error?: string;
}

export interface PhoneAccessResult {
  enabled: boolean;
  defaults: { read: PhoneReadMode; send: PhoneSendMode };
  phones: PhoneAccess[];
}

export interface PhoneAsk {
  askId: string;
  deviceName: string;
  chat: string;
  chatName: string;
  preview: string;
  createdAtMs: number;
}

export interface PhonePairingClient {
  computerName(): Promise<string | null | undefined>;
  phoneAccess(): Promise<PhoneAccessResult>;
  phoneAsks(): Promise<{ asks?: PhoneAsk[] }>;
  pairStart(pin?: string, proof?: OwnerProof): Promise<PairingStarted>;
  pairReject(pairingId: string): Promise<unknown>;
  phoneAccessSet(deviceId: string, change: { read?: PhoneReadMode; send?: PhoneSendMode }): Promise<unknown>;
  phoneAdminSet(deviceId: string, allow: boolean): Promise<unknown>;
  phoneAnswer(askId: string, allow: boolean): Promise<unknown>;
}

export interface QrColors {
  background: string;
  foreground: string;
}

export interface PhonePairingLabels {
  adminApprovals: string;
  adminApprovalsFor: (name: string) => string;
  allow: string;
  answerWithin: (secs: number) => string;
  approvalsStillWork: string;
  approve: string;
  askMe: string;
  cancelPairing: string;
  codeTooLong: string;
  deny: string;
  listenOff: string;
  noEndpoint: string;
  noRelay: string;
  off: string;
  on: string;
  pairDescription: string;
  pairPhone: string;
  pairedPhones: string;
  phoneDefaults: (read: string, send: string) => string;
  phoneSendWaiting: string;
  phonesOff: string;
  policyUnreadable: (error: string) => string;
  qrAria: string;
  read: string;
  readAccessFor: (name: string) => string;
  revokeQuestion: string;
  scanInstructions: (time: string) => string;
  scanTitle: string;
  send: string;
  sendAccessFor: (name: string) => string;
  timedOut: string;
  turnOnListen: string;
  wantsToSend: (device: string, chat: string) => string;
}

export interface PhonePairingClassNames {
  group?: string;
  rows?: string;
  row?: string;
  stack?: string;
  note?: string;
  text?: string;
  sub?: string;
  line?: string;
  control?: string;
  input?: string;
  error?: string;
}

export interface PhonePairingViewProps {
  pairingOpen: boolean;
  busy: boolean;
  run: DevicesRun;
  client: PhonePairingClient;
  owner: Pick<DevicesOwner, "platformProof" | "proof" | "problem">;
  OwnerCard: ComponentType<OwnerCardProps>;
  isListenOff: (error: unknown) => boolean;
  turnOnListen: () => Promise<unknown>;
  /** The pairing link's scheme and action, before the query. */
  linkBase: string;
  unnamedComputer: string;
  qrColors: QrColors;
  /** Groups shown after the phone groups. */
  after?: ReactNode;
  labels: PhonePairingLabels;
  classNames?: PhonePairingClassNames;
  locale: () => string | undefined;
}

const ASK_WINDOW_MS = 60_000;
const POLL_MS = 2000;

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

function QrCode({ text, colors, labels: t, c }: { text: string; colors: QrColors; labels: PhonePairingLabels; c: PhonePairingClassNames }) {
  const drawn = useMemo(() => {
    try { return qrSvgPath(qrMatrix(text)); } catch { return null; }
  }, [text]);
  if (!drawn) return <div className={c.error} role="alert">{t.codeTooLong}</div>;
  return (
    <svg role="img" aria-label={t.qrAria} viewBox={`0 0 ${drawn.size} ${drawn.size}`} width={224} height={224}
      shapeRendering="crispEdges" style={{ background: colors.background, borderRadius: 8 }}>
      <path d={drawn.path} fill={colors.foreground} />
    </svg>
  );
}

export function PhonePairingView({ pairingOpen, busy, run, client, owner, OwnerCard, isListenOff, turnOnListen: listenOnSwitch, linkBase, unnamedComputer, qrColors, after, labels: t, classNames: c = {}, locale }: PhonePairingViewProps) {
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
  const useTypedPin = () => { touchTurn.current++; setWaiting(false); };

  const cancel = () => run(async () => {
    if (!started) return;
    await client.pairReject(started.pairingId);
    setStarted(null);
  });

  const turnOn = () => run(async () => {
    await listenOnSwitch();
    setListenOff(false);
  });

  const setMode = (p: PhoneAccess, change: { read?: PhoneReadMode; send?: PhoneSendMode }) =>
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

  const answer = (ask: PhoneAsk, allow: boolean) => run(async () => {
    await client.phoneAnswer(ask.askId, allow);
    setAsks((cur) => cur.filter((a) => a.askId !== ask.askId));
  });

  return (
    <>
      {asks.map((ask) => {
        const left = secondsLeft(ask.createdAtMs + ASK_WINDOW_MS, now);
        return (
          <div className={c.rows} role="group" aria-label={t.phoneSendWaiting} key={ask.askId} style={{ marginBottom: 12 }}>
            <div className={c.row}>
              <div className={c.text}>
                <strong>{t.wantsToSend(ask.deviceName, ask.chatName || ask.chat)}</strong>
                <div className={c.sub} style={{ overflowWrap: "anywhere" }}>{ask.preview}</div>
                <div className={c.sub}>{left > 0 ? t.answerWithin(left) : t.timedOut}</div>
              </div>
            </div>
            <div className={c.row}>
              <div className={c.line}>
                <Button size="sm" variant="primary" disabled={busy || left === 0} onClick={() => void answer(ask, true)}>{t.approve}</Button>
                <Button size="sm" variant="secondary" disabled={busy} onClick={() => void answer(ask, false)}>{t.deny}</Button>
              </div>
            </div>
          </div>
        );
      })}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.pairPhone}>
        {error && <div className={c.error} role="alert">{error}</div>}
        <SettingRow className={c.row}
          label={t.pairPhone}
          description={t.pairDescription}
        >
          <Button size="sm" variant="secondary" disabled={busy || started !== null || pairingOpen} onClick={startPair}>{t.pairPhone}</Button>
        </SettingRow>
        {gate && <OwnerCard title={t.pairPhone} busy={busy} problem={problem} waiting={waiting} onSubmit={(pin) => void confirm(pin)} onCancel={() => (waiting ? useTypedPin() : setGate(false))} />}
        {listenOff && (
          <SettingRow className={c.row} label={t.listenOff}>
            <Button size="sm" variant="secondary" disabled={busy} onClick={() => void turnOn()}>{t.turnOnListen}</Button>
          </SettingRow>
        )}
        {started && !pairingOpen && (
          <div className={c.row} style={{ alignItems: "flex-start", gap: 16 }}>
            {uri ? <QrCode text={uri} colors={qrColors} labels={t} c={c} /> : <div className={c.error} role="alert">{t.noEndpoint}</div>}
            <div className={c.text}>
              <strong>{t.scanTitle}</strong>
              <div className={c.sub}>
                {t.scanInstructions(new Date(started.expiresAtMs).toLocaleTimeString(locale(), { hour: "2-digit", minute: "2-digit" }))}
              </div>
              {!started.relayUrl && <div className={c.sub}>{t.noRelay}</div>}
              <div className={c.line} style={{ marginTop: 8 }}>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => void cancel()}>{t.cancelPairing}</Button>
              </div>
            </div>
          </div>
        )}
      </SettingsGroup>

      {access && access.phones.length > 0 && (
        <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.pairedPhones}>
          {!access.enabled && (
            <div className={c.note} role="status">{t.phonesOff}</div>
          )}
          {access.phones.map((p) => (
            <SettingRow className={c.row} key={p.deviceId} label={p.name}
              description={t.phoneDefaults(access.defaults.read, access.defaults.send)}>
              {p.error ? (
                <Badge tone="warn">{t.policyUnreadable(p.error)}</Badge>
              ) : (
                <div className={c.line}>
                  <label className={c.sub}>{t.read}{" "}
                    <Select label={t.readAccessFor(p.name)} value={p.read ?? "allow"} disabled={busy}
                      onChange={(v) => void setMode(p, { read: v as PhoneReadMode })}
                      options={[{ value: "allow", label: t.allow }, { value: "deny", label: t.deny }]} />
                  </label>
                  <label className={c.sub}>{t.send}{" "}
                    <Select label={t.sendAccessFor(p.name)} value={p.send ?? "ask"} disabled={busy}
                      onChange={(v) => void setMode(p, { send: v as PhoneSendMode })}
                      options={[{ value: "allow", label: t.allow }, { value: "ask", label: t.askMe }, { value: "deny", label: t.deny }]} />
                  </label>
                  <label className={c.sub}>{t.adminApprovals}{" "}
                    <Select label={t.adminApprovalsFor(p.name)} value={p.admin ? "on" : "off"} disabled={busy}
                      onChange={(v) => (v === "on" ? void setAdmin(p, true) : setRevoking(p.deviceId))}
                      options={[{ value: "off", label: t.off }, { value: "on", label: t.on }]} />
                  </label>
                  {revoking === p.deviceId && (
                    <div className={c.line} role="alertdialog" aria-label={t.revokeQuestion}>
                      <strong>{t.revokeQuestion}</strong>
                      <Button disabled={busy} onClick={() => void setAdmin(p, false)}>{t.approve}</Button>
                      <Button disabled={busy} onClick={() => { setRevoking(null); setAdminNote(t.approvalsStillWork); }}>{t.deny}</Button>
                    </div>
                  )}
                  {adminNote && <div className={c.sub} role="status">{adminNote}</div>}
                </div>
              )}
            </SettingRow>
          ))}
        </SettingsGroup>
      )}
      {after}
    </>
  );
}
