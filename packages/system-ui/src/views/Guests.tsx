// Guest links: make one behind the owner's proof, approve the guest that joins, revoke one or stop them all. The host
// owns the commands, the owner proof and its card, and every word.
import { useEffect, useRef, useState, type ComponentType } from "react";
import { Badge, Button, ConfirmDialog, Select } from "@rightkit/react-shell/react";
import { formatCountdown } from "@rightkit/platform-ui/countdown";
import { errText, SettingRow, SettingsGroup } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";
import type { DevicesRun, JoinCreated, OwnerCardProps, OwnerProof } from "./Devices.js";

export interface GuestRecord {
  deviceId: string;
  name: string;
  status: "pending" | "approved" | "lapsed";
  checkCode: string;
  reportedSession: string | null;
  approvedAtMs: number | null;
  leaseExpiresAtMs: number;
  lastSeenMs: number | null;
}

export interface GuestLink extends JoinCreated {
  linux?: Record<string, { size: number; sha256: string; glibc: string; command: string }>;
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
  active: string;
  approveCode: (check: string) => string;
  approvedAt: (time: string) => string;
  cancel: string;
  code: (check: string) => string;
  copied: string;
  copy: string;
  copyLinuxCommand: string;
  guestLease: string;
  guests: string;
  lapsed: string;
  lastSeen: (time: string) => string;
  learnedAt: (time: string) => string;
  leaseEightHours: string;
  leaseEnds: (time: string) => string;
  leaseOneDay: string;
  leaseSevenDays: string;
  linuxArchitecture: string;
  linuxBox: string;
  linuxChoose: string;
  linuxGlibcTail: string;
  linuxSha256Match: string;
  linuxSizeBytes: string;
  makeLinkDescription: string;
  makeLinkLabel: string;
  makeLinkTitle: string;
  mintedApproved: string;
  noLinuxBuild: string;
  noLinuxOffered: (reason: string) => string;
  notSeenYet: string;
  pinNote: string;
  reportsItself: (session: string) => string;
  revoke: string;
  revokeBody: string;
  revokeTitle: (name: string) => string;
  runOnBox: string;
  stopAllBody: string;
  stopAllDescription: string;
  stopAllLabel: string;
  stopAllTitle: string;
  touchId: string;
  waitingForYou: string;
  windowsHello: string;
  worksOnce: (countdown: string) => string;
}

export interface GuestsClassNames {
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

export interface GuestsViewProps {
  busy: boolean;
  run: DevicesRun;
  client: GuestsClient;
  owner: GuestsOwner;
  OwnerCard: ComponentType<OwnerCardProps>;
  labels: GuestsLabels;
  classNames?: GuestsClassNames;
  locale: () => string | undefined;
}

const POLL_MS = 3000;

const when = (ms: number, locale: string | undefined): string =>
  new Date(ms).toLocaleString(locale, { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });

function countdown(ms: number, now: number): string {
  return formatCountdown(Math.round((ms - now) / 1000));
}

function describe(g: GuestRecord, t: GuestsLabels, locale: string | undefined): string {
  const introduced = g.checkCode === "";
  const parts = introduced ? [t.mintedApproved] : [t.code(g.checkCode)];
  if (g.reportedSession) parts.push(t.reportsItself(g.reportedSession));
  if (g.approvedAtMs != null) parts.push(introduced ? t.learnedAt(when(g.approvedAtMs, locale)) : t.approvedAt(when(g.approvedAtMs, locale)));
  parts.push(t.leaseEnds(when(g.leaseExpiresAtMs, locale)));
  parts.push(g.lastSeenMs != null ? t.lastSeen(when(g.lastSeenMs, locale)) : t.notSeenYet);
  return parts.join(" · ");
}

export function GuestsView({ busy, run, client, owner, OwnerCard, labels: t, classNames: c = {}, locale }: GuestsViewProps) {
  const LEASE = [
    { label: t.leaseEightHours, ms: 8 * 60 * 60 * 1000 },
    { label: t.leaseOneDay, ms: 24 * 60 * 60 * 1000 },
    { label: t.leaseSevenDays, ms: 7 * 24 * 60 * 60 * 1000 },
  ];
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

  return (
    <>
      {gate && (
        <OwnerCard title={t.makeLinkTitle} busy={busy} problem={problem} waiting={waiting}
          via={owner.platformProof ? t.touchId : t.windowsHello}
          pinSet={pinSet}
          onRetry={() => (owner.platformProof ? tryBiometric() : startMake())}
          onSetPin={setNewPin}
          note={t.pinNote}
          onSubmit={(pin) => (owner.platformProof ? tryBiometric(pin) : void confirmMake(pin))}
          onCancel={() => { if (waiting) { touchTurn.current++; setWaiting(false); } else setGate(false); }} />
      )}

      <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.guests}>
        <SettingRow className={c.row}
          label={t.makeLinkLabel}
          description={t.makeLinkDescription}
        >
          <div className={c.line}>
            <Select label={t.guestLease} value={String(lease)} disabled={busy || link !== null}
              onChange={(v) => setLease(Number(v))}
              options={LEASE.map((l) => ({ value: String(l.ms), label: l.label }))} />
            <Button size="sm" variant="secondary" disabled={busy || link !== null} onClick={startMake}>{t.makeLinkLabel}</Button>
          </div>
        </SettingRow>
        {link && (
          <div className={c.row} style={{ alignItems: "flex-start" }}>
            <div className={c.text}>
              <strong>{t.runOnBox}</strong>
              <div><code style={{ overflowWrap: "anywhere", userSelect: "all" }}>{link.command}</code></div>
              <div className={c.sub}>
                {t.worksOnce(countdown(link.expiresAtMs, now))}
              </div>
              <div className={c.sub} style={{ marginTop: 8 }}>
                {link.linux && linuxArch && link.linux[linuxArch] ? (
                  <>
                    <strong>{t.linuxBox}</strong>
                    <div className={c.line}>
                      <Select label={t.linuxArchitecture} value={linuxArch} onChange={(v) => { setLinuxArch(v); setCopiedLinux(false); }}
                        options={Object.keys(link.linux).map((a) => ({ value: a, label: a }))} />
                      <Button size="sm" variant="secondary" disabled={busy} onClick={copyLinux}>{copiedLinux ? t.copied : t.copyLinuxCommand}</Button>
                    </div>
                    <div>
                      {t.linuxChoose}{link.linux[linuxArch].size}{t.linuxSizeBytes}{link.linux[linuxArch].sha256}{t.linuxSha256Match}{link.linux[linuxArch].glibc}{t.linuxGlibcTail}
                    </div>
                  </>
                ) : (
                  <div>{t.noLinuxOffered(link.linuxUnavailable ?? t.noLinuxBuild)}</div>
                )}
              </div>
              <div className={c.line} style={{ marginTop: 8 }}>
                <Button size="sm" variant="primary" disabled={busy} onClick={copyLink}>{copied ? t.copied : t.copy}</Button>
                <Button size="sm" variant="ghost" disabled={busy} onClick={() => void cancelMake()}>{t.cancel}</Button>
              </div>
            </div>
          </div>
        )}
        {(guests?.length ?? 0) > 0 || link !== null ? (
          <SettingRow className={c.row}
            label={t.stopAllLabel}
            description={t.stopAllDescription}
          >
            <Button size="sm" variant="ghost" disabled={busy} onClick={() => setStopping(true)}>{t.stopAllLabel}</Button>
          </SettingRow>
        ) : null}
        {guests?.map((g) => (
          <SettingRow className={c.row} key={g.deviceId} label={g.name} description={describe(g, t, locale())}>
            <div className={c.line}>
              <Badge tone={g.status === "approved" ? "ok" : "warn"}>
                {g.status === "approved" ? t.active : g.status === "pending" ? t.waitingForYou : t.lapsed}
              </Badge>
              {g.status === "pending" && (
                <Button size="sm" variant="primary" disabled={busy} onClick={() => void approve(g)}>{t.approveCode(g.checkCode)}</Button>
              )}
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRevoking(g)}>{t.revoke}</Button>
            </div>
          </SettingRow>
        ))}
      </SettingsGroup>

      {stopping && (
        <ConfirmDialog danger title={t.stopAllTitle}
          description={t.stopAllBody}
          confirmLabel={t.stopAllLabel} onConfirm={confirmStop} onCancel={() => setStopping(false)} />
      )}

      {revoking && (
        <ConfirmDialog danger title={t.revokeTitle(revoking.name)}
          description={t.revokeBody}
          confirmLabel={t.revoke} onConfirm={confirmRevoke} onCancel={() => setRevoking(null)} />
      )}
    </>
  );
}
