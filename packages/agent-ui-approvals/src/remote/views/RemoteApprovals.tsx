import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button, Input } from "@rightkit/react-shell/react";
import { pendingApprovals, remoteApprovalsApi, remoteUnlockApi, type RemoteApproval } from "../api.js";
import { SettingRow, SettingsItem } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "@rightkit/system-ui/visible";
import { hostAppName } from "../../appName.js";

/** How often the list is re-read while Settings is open, so a new request shows up without a reload. */
const REFRESH_MS = 5000;

/**
 * Every user-visible string of the view. A host passes its own catalog section (any subset);
 * missing keys fall back to the English defaults, which read the product name from `hostAppName()`.
 */
export interface RemoteApprovalsStrings {
  waitingLabel: string;
  waitingDescription: string;
  refresh: string;
  unavailableLabel: string;
  nothingWaitingLabel: string;
  nothingWaitingDescription: string;
  unlockChat: string;
  terminalSession: string;
  openAppStanding: string;
  formFillStanding: string;
  doorGateway: string;
  doorPulse: string;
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

/** The English defaults, built when the view renders so they carry the name set by `setHostAppName`. */
export function defaultRemoteApprovalsStrings(app: string = hostAppName()): RemoteApprovalsStrings {
  return {
    waitingLabel: "Waiting for your approval",
    waitingDescription:
      "Changes that remote tools asked to make here: a file change or a terminal session. Nothing runs until you approve it. A request expires after 10 minutes, and an approval is used once.",
    refresh: "Refresh",
    unavailableLabel: "Approvals unavailable",
    nothingWaitingLabel: "Nothing is waiting",
    nothingWaitingDescription: "A request appears here when a remote tool needs your approval.",
    unlockChat: "Unlock a chat",
    terminalSession: "Terminal session",
    openAppStanding: "Open app (standing)",
    formFillStanding: "Form fill (standing)",
    doorGateway: "ChatGPT (gateway)",
    doorPulse: `This computer (${app.toLowerCase()})`,
    requestLabel: (tool) => `${tool} request`,
    fromLine: (door) => `From ${door}`,
    clientSuffix: (client) => ` (${client})`,
    noPinSetError: `No ${app} PIN is set. Set one in Settings > General > Remote access > ${app} PIN, or unlock from the ${app} notch.`,
    noPinRow: `No ${app} PIN is set. Set one in the ${app} PIN row above, or unlock from the ${app} notch with Touch ID or Windows Hello.`,
    pinLabel: `${app} PIN`,
    unlockWithPin: "Unlock with PIN",
    deny: "Deny",
    unlockNotchHint: `or unlock from the ${app} notch with Touch ID or Windows Hello`,
    approveWithPin: "Approve with PIN",
  };
}

/**
 * The calls the view makes. A host whose commands take a different argument shape, or which reads
 * the pending list more strictly, passes its own; the default is this package's `remoteApprovalsApi`
 * and `remoteUnlockApi`.
 */
export interface RemoteApprovalsTransport {
  /** The pending requests, already parsed; a rejection is shown as "Approvals unavailable". */
  pending: () => Promise<RemoteApproval[]>;
  decide: (a: RemoteApproval, approve: boolean, pin?: string) => Promise<unknown>;
  unlockPinStatus: () => Promise<unknown>;
  unlockDecide: (a: RemoteApproval, approve: boolean, pin?: string) => Promise<unknown>;
}

export const defaultRemoteApprovalsTransport: RemoteApprovalsTransport = {
  pending: () => remoteApprovalsApi.pending().then(pendingApprovals),
  decide: remoteApprovalsApi.decide,
  unlockPinStatus: remoteUnlockApi.pinStatus,
  unlockDecide: remoteUnlockApi.decide,
};

/** Class names on the view's groups and rows; each replaces the default named beside it. */
export interface RemoteApprovalsClassNames {
  /** Every row (default `ck-set`). */
  row?: string;
  /** A request's row (default `ck-set ck-stack`). */
  item?: string;
  /** The scrolling summary box (default `ck-approval-summary`). */
  summary?: string;
  /** The text column of a request (default `ck-text`). */
  text?: string;
  /** The controls of a request (default `ck-ctl`). */
  controls?: string;
  /** Secondary text (default `ck-sub`). */
  sub?: string;
  /** The PIN field (default `ck-input`). */
  input?: string;
}

export interface RemoteApprovalsProps {
  strings?: Partial<RemoteApprovalsStrings>;
  transport?: RemoteApprovalsTransport;
  classNames?: RemoteApprovalsClassNames;
}

const errorText = (e: unknown): string => (typeof e === "string" ? e : e instanceof Error ? e.message : String(e));

/** An unlock request: a chat asking to act on this computer, answered with the host app PIN, the notch, or Deny. */
const isUnlock = (a: RemoteApproval): boolean => a.scope === "unlock";

/**
 * Settings > Remote: the requests waiting for the owner's answer. Each one is a change to this computer
 * (a file change, a terminal session) that the remote tools asked for and that does not run until
 * Approve. Refuses clearly when the host app's engine is not attached: nothing is approved from this page
 * without it.
 */
export function RemoteApprovals({ strings, transport = defaultRemoteApprovalsTransport, classNames }: RemoteApprovalsProps = {}) {
  const s = useMemo(() => ({ ...defaultRemoteApprovalsStrings(), ...strings }), [strings]);
  const cn = {
    row: classNames?.row ?? "ck-set",
    item: classNames?.item ?? "ck-set ck-stack",
    summary: classNames?.summary ?? "ck-approval-summary",
    text: classNames?.text ?? "ck-text",
    controls: classNames?.controls ?? "ck-ctl",
    sub: classNames?.sub ?? "ck-sub",
    input: classNames?.input ?? "ck-input",
  };

  const toolLabel = (a: RemoteApproval): string => {
    if (a.kind === "session" && a.scope === "unlock") return s.unlockChat;
    if (a.kind === "session" && a.scope === "terminal") return s.terminalSession;
    if (a.kind === "session" && a.scope.startsWith("launch:")) return s.openAppStanding;
    if (a.kind === "session" && a.scope.startsWith("fill:")) return s.formFillStanding;
    return a.scope;
  };
  const doorLabel = (origin: string): string => (origin === "gateway" ? s.doorGateway : s.doorPulse);

  /** The engine's unlock refusals arrive as "code: message"; show the message, and point to the PIN row when none is set. */
  const unlockErrorText = (e: unknown): string => {
    const text = errorText(e);
    const m = /^(pin_not_set|pin_wrong|pin_locked|pin_invalid|approval_changed|unlock_needs_auth): (.*)$/s.exec(text);
    if (!m) return text;
    return m[1] === "pin_not_set" ? s.noPinSetError : m[2];
  };

  // Held in a ref so a host passing a new transport object on each render does not restart the poll.
  const transportRef = useRef(transport);
  transportRef.current = transport;

  const [items, setItems] = useState<RemoteApproval[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  const load = useCallback(() => {
    transportRef.current
      .pending()
      .then((list) => {
        setItems(list);
        setError(null);
      })
      .catch((e: unknown) => {
        setItems([]);
        setError(errorText(e));
      });
  }, []);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  // The PIN being typed per request id; held only while typed, cleared on submit, never logged.
  const [pins, setPins] = useState<Record<string, string>>({});
  const [pinSet, setPinSet] = useState<boolean | null>(null);

  useEffect(() => {
    if (!items.some(isUnlock)) return;
    transportRef.current.unlockPinStatus()
      .then((r) => setPinSet(Boolean((r as { set?: unknown } | null)?.set)))
      .catch(() => setPinSet(null));
  }, [items]);

  const decide = (a: RemoteApproval, approve: boolean, pin?: string) => {
    setBusy(a.id);
    setPins((p) => ({ ...p, [a.id]: "" }));
    (isUnlock(a) ? transportRef.current.unlockDecide(a, approve, pin) : transportRef.current.decide(a, approve, pin))
      .then(() => { setError(null); })
      .catch((e: unknown) => { setError(unlockErrorText(e)); })
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  const pinInput = (a: RemoteApproval) => (
    <Input type="password" className={cn.input} aria-label={s.pinLabel} placeholder={s.pinLabel}
      autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false}
      value={pins[a.id] ?? ""}
      onChange={(e) => { const v = e.target.value; setPins((p) => ({ ...p, [a.id]: v })); }}
      onKeyDown={(e) => { if (e.key === "Enter" && busy === null && (pins[a.id] ?? "") !== "") decide(a, true, pins[a.id]); }} />
  );

  return (
    <>
      <SettingRow className={cn.row} label={s.waitingLabel} description={s.waitingDescription}>
        <Button size="sm" variant="ghost" onClick={load}>{s.refresh}</Button>
      </SettingRow>
      {error !== null && (
        <SettingRow className={cn.row} label={s.unavailableLabel} description={error}>{null}</SettingRow>
      )}
      {error === null && items.length === 0 && (
        <SettingRow className={cn.row} label={s.nothingWaitingLabel} description={s.nothingWaitingDescription}>{null}</SettingRow>
      )}
      {items.map((a) => (
        <SettingsItem key={a.id} text={`${toolLabel(a)} ${a.summary}`} className={cn.item}>
          <div className={cn.text}>
            <strong>{toolLabel(a)}</strong>
            {/* The whole summary, wrapped; a long one scrolls inside this box so Approve and Deny stay in view. */}
            <div className={cn.summary} role="region" tabIndex={0} aria-label={s.requestLabel(toolLabel(a))}>{a.summary}</div>
            <span className={cn.sub}>{s.fromLine(doorLabel(a.origin))}{a.client ? s.clientSuffix(a.client) : ""}</span>
          </div>
          {isUnlock(a) ? (
            <div className={cn.controls}>
              {pinSet === false ? (
                <span className={cn.sub}>{s.noPinRow}</span>
              ) : (
                <>
                  {pinInput(a)}
                  <Button size="sm" variant="primary" disabled={busy !== null || (pins[a.id] ?? "") === ""}
                    onClick={() => decide(a, true, pins[a.id])}>{s.unlockWithPin}</Button>
                </>
              )}
              <Button size="sm" variant="secondary" disabled={busy !== null} onClick={() => decide(a, false)}>{s.deny}</Button>
              <span className={cn.sub}>{s.unlockNotchHint}</span>
            </div>
          ) : (
            <div className={cn.controls}>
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
