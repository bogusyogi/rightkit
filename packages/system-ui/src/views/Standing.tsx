// Standing instructions, schedules and the owner's own addresses. The host owns the commands, words and classes.
import { useCallback, useEffect, useState } from "react";
import { Badge, Button, Card, Input } from "@rightkit/react-shell/react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";

export interface ScheduleRow {
  id: string;
  label: string;
  misfire: "skip" | "coalesce" | "catch_up";
  nextRuns: number[];
  digest: string;
  confirmed: boolean;
  confirmedAt: number | null;
}

export interface RuleRow {
  id: string;
  revision: number;
  sentence: string;
  examples?: { allow: string; ask: string; deny: string };
  trigger: { type: string; scheduleId?: string; checkId?: string; category?: string; sender?: string };
  action: { type: string; text?: string; recipe?: string };
  enabled: boolean;
  active: boolean;
  approvedRevision: number | null;
}

export interface StandingClient {
  ownerAddresses(): Promise<{ addresses: string[] }>;
  addOwnerAddress(address: string): Promise<unknown>;
  removeOwnerAddress(address: string): Promise<unknown>;
  schedules(): Promise<{ schedules: ScheduleRow[] }>;
  confirmSchedule(id: string, digest: string): Promise<unknown>;
  removeSchedule(id: string): Promise<unknown>;
  rules(): Promise<{ rules: RuleRow[]; logOnly: string[] }>;
  approveRule(id: string, revision: number, logOnly: boolean): Promise<unknown>;
}

export interface InboxCardClassNames {
  card?: string;
  finding?: string;
  actions?: string;
  head?: string;
  badges?: string;
  error?: string;
  input?: string;
}

export interface StandingLabels {
  add: string;
  addressPlaceholder: string;
  approveAndSwitch: string;
  approveLogOnly: string;
  confirmTimes: string;
  logOnly: string;
  nextRuns: (times: string) => string;
  none: string;
  oneRunMissed: string;
  ownAddresses: string;
  ownAddressesNote: string;
  proposed: (revision: number, sentence: string) => string;
  remove: string;
  ruleLabel: (id: string) => string;
  runsEachMissed: string;
  scheduleLabel: (name: string) => string;
  scheduled: string;
  skipsMissed: string;
  switchedOn: string;
  waitingForYou: string;
  yourAddressLabel: string;
}

const REFRESH_MS = 5_000;

function RuleExamples({ rule }: { rule: RuleRow }) {
  if (!rule.examples) return null;
  const { allow, ask, deny } = rule.examples;
  return (
    <ul className="muted">
      <li>{allow}</li>
      <li>{ask}</li>
      <li>{deny}</li>
    </ul>
  );
}

export function StandingView({ client, labels: t, classNames: c = {}, locale }: {
  client: StandingClient;
  labels: StandingLabels;
  classNames?: InboxCardClassNames;
  locale: () => string | undefined;
}) {
  const when = (seconds: number): string => new Date(seconds * 1000).toLocaleString(locale());
  const [schedules, setSchedules] = useState<ScheduleRow[]>([]);
  const [rules, setRules] = useState<RuleRow[]>([]);
  const [logOnly, setLogOnly] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [owner, setOwner] = useState<string[]>([]);
  const [typed, setTyped] = useState("");

  const load = useCallback(() => {
    client.schedules().then((a) => setSchedules(Array.isArray(a.schedules) ? a.schedules : [])).catch(() => setSchedules([]));
    client.ownerAddresses().then((a) => setOwner(Array.isArray(a.addresses) ? a.addresses : [])).catch(() => setOwner([]));
    client.rules().then((a) => {
      setRules(Array.isArray(a.rules) ? a.rules : []);
      setLogOnly(Array.isArray(a.logOnly) ? a.logOnly : []);
    }).catch(() => {
      setRules([]);
      setLogOnly([]);
    });
  }, [client]);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  const run = (key: string, work: () => Promise<unknown>) => {
    setBusy(key);
    work()
      .then(() => setError(null))
      .catch((e: unknown) => setError(errText(e)))
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  const waitingRules = rules.filter((r) => !r.active);
  const activeRules = rules.filter((r) => r.active);

  return (
    <>
      {error !== null && <p className={c.error} role="alert">{error}</p>}
      <Card as="section" className={c.card} label={t.ownAddresses}>
        <strong className={c.finding}>{t.ownAddresses}</strong>
        <p className="muted">{t.ownAddressesNote}</p>
        {owner.map((address) => (
          <div key={address} className={c.actions}>
            <span>{address}</span>
            <Button size="sm" variant="secondary" disabled={busy !== null} onClick={() => run(address, () => client.removeOwnerAddress(address))}>{t.remove}</Button>
          </div>
        ))}
        <div className={c.actions}>
          <Input className={c.input} aria-label={t.yourAddressLabel} placeholder={t.addressPlaceholder} autoComplete="off" spellCheck={false}
            value={typed} onChange={(e) => setTyped(e.target.value)} />
          <Button size="sm" variant="primary" disabled={busy !== null || typed.trim() === ""}
            onClick={() => run("owner-add", () => client.addOwnerAddress(typed.trim()).then(() => setTyped("")))}>{t.add}</Button>
        </div>
      </Card>
      {schedules.map((s) => (
        <Card key={s.id} as="article" className={c.card} label={t.scheduleLabel(s.label || s.id)}>
          <div className={c.head}>
            <strong className={c.finding}>{s.label || s.id}</strong>
            <span className={c.badges}>
              <Badge tone={s.confirmed ? "ok" : "warn"}>{s.confirmed ? t.scheduled : t.waitingForYou}</Badge>
              <Badge>{s.misfire === "catch_up" ? t.runsEachMissed : s.misfire === "coalesce" ? t.oneRunMissed : t.skipsMissed}</Badge>
            </span>
          </div>
          <p className="muted">{t.nextRuns(s.nextRuns.length > 0 ? s.nextRuns.map(when).join("; ") : t.none)}</p>
          <div className={c.actions}>
            {!s.confirmed && (
              <Button size="sm" variant="primary" disabled={busy !== null} onClick={() => run(s.id, () => client.confirmSchedule(s.id, s.digest))}>
                {t.confirmTimes}
              </Button>
            )}
            <Button size="sm" variant="secondary" disabled={busy !== null} onClick={() => run(s.id, () => client.removeSchedule(s.id))}>{t.remove}</Button>
          </div>
        </Card>
      ))}
      {waitingRules.map((r) => (
        <Card key={r.id} as="article" className={c.card} label={t.ruleLabel(r.id)}>
          <div className={c.head}>
            <strong className={c.finding}>{r.id}</strong>
            <span className={c.badges}><Badge tone="warn">{t.waitingForYou}</Badge></span>
          </div>
          <p className="muted">{t.proposed(r.revision, r.sentence)}</p>
          <RuleExamples rule={r} />
          <div className={c.actions}>
            <Button size="sm" variant="primary" disabled={busy !== null} onClick={() => run(r.id, () => client.approveRule(r.id, r.revision, false))}>
              {t.approveAndSwitch}
            </Button>
            <Button size="sm" variant="secondary" disabled={busy !== null} onClick={() => run(r.id, () => client.approveRule(r.id, r.revision, true))}>
              {t.approveLogOnly}
            </Button>
          </div>
        </Card>
      ))}
      {activeRules.map((r) => (
        <Card key={r.id} as="article" className={c.card} label={t.ruleLabel(r.id)}>
          <div className={c.head}>
            <strong className={c.finding}>{r.id}</strong>
            <span className={c.badges}>
              <Badge tone={logOnly.includes(r.id) ? "warn" : "ok"}>{logOnly.includes(r.id) ? t.logOnly : t.switchedOn}</Badge>
            </span>
          </div>
          <p className="muted">{r.sentence}</p>
          <RuleExamples rule={r} />
        </Card>
      ))}
    </>
  );
}
