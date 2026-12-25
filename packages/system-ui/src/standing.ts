// Standing instructions, schedules and the owner's own addresses: the wire types, the refresh state machine and the adds,
// removes, confirmations and approvals. The host draws every card and owns every word.
import { useCallback, useEffect, useState } from "react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

export interface ScheduleRow {
  id: string;
  label: string;
  misfire: "skip" | "coalesce" | "catch_up";
  nextRuns: number[];
  digest: string;
  confirmed: boolean;
  confirmedAt: number | null;
  /** The host's words for what the schedule runs. A card that asks for confirmation shows it. */
  action?: string;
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

const REFRESH_MS = 5_000;

/** The standing instructions and schedules, read every few seconds, and the actions on them. */
export function useStanding(client: StandingClient) {
  const [schedules, setSchedules] = useState<ScheduleRow[]>([]);
  const [rules, setRules] = useState<RuleRow[]>([]);
  const [logOnly, setLogOnly] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [owner, setOwner] = useState<string[]>([]);
  const [typed, setTyped] = useState("");

  const load = useCallback(() => {
    client
      .schedules()
      .then((a) => setSchedules(Array.isArray(a.schedules) ? a.schedules : []))
      .catch(() => setSchedules([]));
    client
      .ownerAddresses()
      .then((a) => setOwner(Array.isArray(a.addresses) ? a.addresses : []))
      .catch(() => setOwner([]));
    client
      .rules()
      .then((a) => {
        setRules(Array.isArray(a.rules) ? a.rules : []);
        setLogOnly(Array.isArray(a.logOnly) ? a.logOnly : []);
      })
      .catch(() => {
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

  return {
    schedules,
    owner,
    logOnly,
    error,
    busy,
    typed,
    setTyped,
    canAdd: busy === null && typed.trim() !== "",
    waitingRules: rules.filter((r) => !r.active),
    activeRules: rules.filter((r) => r.active),
    addOwner: () => run("owner-add", () => client.addOwnerAddress(typed.trim()).then(() => setTyped(""))),
    removeOwner: (address: string) => run(address, () => client.removeOwnerAddress(address)),
    confirmSchedule: (s: ScheduleRow) => run(s.id, () => client.confirmSchedule(s.id, s.digest)),
    removeSchedule: (id: string) => run(id, () => client.removeSchedule(id)),
    approveRule: (r: RuleRow, logOnlyChoice: boolean) => run(r.id, () => client.approveRule(r.id, r.revision, logOnlyChoice)),
  };
}
