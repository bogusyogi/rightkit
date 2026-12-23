// The requests remote tools are waiting on: approve with the owner PIN, or deny. An "unlock" scope goes to its own
// decision command and needs a PIN to have been set. The host owns the commands, the polling clock and every word.
import { useCallback, useEffect, useRef, useState } from "react";
import { Button, Input } from "@rightkit/react-shell/react";
import { errText } from "./errors.js";
import { SettingRow } from "./primitives.js";
import { SettingsItem } from "./search.js";

export interface RemoteApproval {
  id: string;
  kind: string;
  scope: string;
  origin: string;
  bind: string;
  summary: string;
  client?: string;
  state: string;
  created: number;
  decided: number;
  lastUsed: number;
}

export interface RemoteApprovalsClient {
  /** The host's answer: `{ items: RemoteApproval[] }`. */
  pending(): Promise<unknown>;
  decide(approval: RemoteApproval, approve: boolean, pin?: string): Promise<unknown>;
  decideUnlock(approval: RemoteApproval, approve: boolean, pin?: string): Promise<unknown>;
  /** The host's answer: `{ set: boolean }`. */
  pinStatus(): Promise<unknown>;
  /** Run `load` again and again until the returned stop is called. */
  poll(load: () => void): () => void;
}

export interface RemoteApprovalsLabels {
  shapeError: string;
  waitingLabel: string;
  waitingDescription: string;
  refresh: string;
  unavailableLabel: string;
  nothingWaitingLabel: string;
  nothingWaitingDescription: string;
  unlockChat: string;
  terminalSession: string;
  openAppStanding: string;
  peerRunStanding: string;
  formFillStanding: string;
  doorGateway: string;
  /** Every origin other than `gateway`. */
  doorLocal: string;
  requestLabel: (tool: string) => string;
  fromLine: (door: string) => string;
  clientSuffix: (client: string) => string;
  noPinSetError: string;
  noPinRow: string;
  pinLabel: string;
  unlockWithPin: string;
  deny: string;
  unlockNotchHint: string;
  approveWithPin: string;
}

export interface RemoteApprovalsClassNames {
  row?: string;
  item?: string;
  text?: string;
  summary?: string;
  sub?: string;
  controls?: string;
  input?: string;
}

export function pendingApprovals(answer: unknown, shapeError: string): RemoteApproval[] {
  const list = (answer as { items?: unknown } | null)?.items;
  if (!Array.isArray(list)) throw new Error(shapeError);
  return (list as RemoteApproval[]).filter((a) => a && typeof a.id === "string");
}

export function unlockErrorText(error: unknown, noPinSetError: string): string {
  const text = errText(error);
  const m = /^(pin_not_set|pin_wrong|pin_locked|pin_invalid|approval_changed|unlock_needs_auth): (.*)$/s.exec(text);
  if (!m) return text;
  return m[1] === "pin_not_set" ? noPinSetError : m[2]!;
}

const isUnlock = (a: RemoteApproval): boolean => a.scope === "unlock";

export function RemoteApprovals({ client, labels: s, classNames: c = {} }: {
  /** Keep this the same object between renders. */
  client: RemoteApprovalsClient;
  labels: RemoteApprovalsLabels;
  classNames?: RemoteApprovalsClassNames;
}) {
  const toolLabel = (a: RemoteApproval): string => {
    if (a.kind === "session" && a.scope === "unlock") return s.unlockChat;
    if (a.kind === "session" && a.scope === "terminal") return s.terminalSession;
    if (a.kind === "session" && a.scope.startsWith("launch:peer-run:")) return s.peerRunStanding;
    if (a.kind === "session" && a.scope.startsWith("launch:")) return s.openAppStanding;
    if (a.kind === "session" && a.scope.startsWith("fill:")) return s.formFillStanding;
    return a.scope;
  };
  const doorLabel = (origin: string): string => (origin === "gateway" ? s.doorGateway : s.doorLocal);

  const labelsRef = useRef(s);
  labelsRef.current = s;

  const [items, setItems] = useState<RemoteApproval[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(() => {
    client
      .pending()
      .then((answer) => {
        setItems(pendingApprovals(answer, labelsRef.current.shapeError));
        setError(null);
      })
      .catch((e: unknown) => {
        setItems([]);
        setError(errText(e));
      });
  }, [client]);

  useEffect(() => {
    load();
    return client.poll(load);
  }, [client, load]);

  const [pins, setPins] = useState<Record<string, string>>({});
  const [pinSet, setPinSet] = useState<boolean | null>(null);

  useEffect(() => {
    if (!items.some(isUnlock)) return;
    client.pinStatus()
      .then((r) => setPinSet(Boolean((r as { set?: unknown } | null)?.set)))
      .catch(() => setPinSet(null));
  }, [client, items]);

  const decide = (a: RemoteApproval, approve: boolean, pin?: string) => {
    setBusy(a.id);
    setPins((p) => ({ ...p, [a.id]: "" }));
    (isUnlock(a) ? client.decideUnlock(a, approve, pin) : client.decide(a, approve, pin))
      .then(() => { setError(null); })
      .catch((e: unknown) => { setError(unlockErrorText(e, s.noPinSetError)); })
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  const pinInput = (a: RemoteApproval) => (
    <Input type="password" className={c.input} aria-label={s.pinLabel} placeholder={s.pinLabel}
      autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false}
      value={pins[a.id] ?? ""}
      onChange={(e) => { const v = e.target.value; setPins((p) => ({ ...p, [a.id]: v })); }}
      onKeyDown={(e) => { if (e.key === "Enter" && busy === null && (pins[a.id] ?? "") !== "") decide(a, true, pins[a.id]); }} />
  );

  return (
    <>
      <SettingRow className={c.row} label={s.waitingLabel} description={s.waitingDescription}>
        <Button size="sm" variant="ghost" onClick={load}>{s.refresh}</Button>
      </SettingRow>
      {error !== null && (
        <SettingRow className={c.row} label={s.unavailableLabel} description={error}>{null}</SettingRow>
      )}
      {error === null && items.length === 0 && (
        <SettingRow className={c.row} label={s.nothingWaitingLabel} description={s.nothingWaitingDescription}>{null}</SettingRow>
      )}
      {items.map((a) => (
        <SettingsItem key={a.id} text={`${toolLabel(a)} ${a.summary}`} className={c.item}>
          <div className={c.text}>
            <strong>{toolLabel(a)}</strong>
            <div className={c.summary} role="region" tabIndex={0} aria-label={s.requestLabel(toolLabel(a))}>{a.summary}</div>
            <span className={c.sub}>{s.fromLine(doorLabel(a.origin))}{a.client ? s.clientSuffix(a.client) : ""}</span>
          </div>
          {isUnlock(a) ? (
            <div className={c.controls}>
              {pinSet === false ? (
                <span className={c.sub}>{s.noPinRow}</span>
              ) : (
                <>
                  {pinInput(a)}
                  <Button size="sm" variant="primary" disabled={busy !== null || (pins[a.id] ?? "") === ""}
                    onClick={() => decide(a, true, pins[a.id])}>{s.unlockWithPin}</Button>
                </>
              )}
              <Button size="sm" variant="secondary" disabled={busy !== null} onClick={() => decide(a, false)}>{s.deny}</Button>
              <span className={c.sub}>{s.unlockNotchHint}</span>
            </div>
          ) : (
            <div className={c.controls}>
              {pinInput(a)}
              <Button size="sm" variant="primary" disabled={busy !== null || (pins[a.id] ?? "") === ""}
                onClick={() => decide(a, true, pins[a.id])}>{s.approveWithPin}</Button>
              <Button size="sm" variant="secondary" disabled={busy !== null} onClick={() => decide(a, false)}>{s.deny}</Button>
            </div>
          )}
        </SettingsItem>
      ))}
    </>
  );
}
