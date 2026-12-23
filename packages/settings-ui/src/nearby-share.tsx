// The nearby-sharing settings of a desktop host: whether this computer is visible and where received files go, the trust
// list of other devices, sends that did not finish, the local-network permission line, and the chat-delivery rows with
// the list of chats seen. The host owns the commands, the polling clock, the chat kinds and every word.
import { Fragment, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { Button, IconButton, Input, SegmentedControl, Toggle } from "@rightkit/react-shell/react";
import { SettingRow, SettingsGroup } from "./primitives.js";

export type TrustChoice = "allow" | "ask" | "deny";

export interface TrustDevice {
  fingerprint: string;
  label: string;
  alias: string;
  model: string | null;
  kind: string | null;
  state: TrustChoice;
  present: boolean;
  verified: boolean;
  proof: "certificate" | "callback" | null;
  firstSeenMs: number;
  lastSeenMs: number;
  refused: number;
}

export interface NearbyChat {
  name: string;
  kind: string;
  status: string;
  device: string;
  local: boolean;
  cwd?: string;
  updatedMs?: number | null;
  liveness?: string;
  unread?: number;
  evicted?: number;
}

export interface ShareState {
  running: boolean;
  error: string | null;
  alias?: string;
  saveDir?: string;
  devices: { fingerprint: string; alias: string; deviceType?: string | null; ip: string; state?: TrustChoice }[];
  trust?: { defaultState: "ask" | "deny"; devices: TrustDevice[] };
  transfers?: { id: string; direction: "send" | "receive"; peer: string; state: string; error?: string | null; retryable?: boolean }[];
  sendRequests?: Record<string, string>;
  notice?: { id: number; text: string } | null;
  warnings: string[];
  localNetwork: "unknown" | "granted" | "blocked";
  chat?: {
    enabled: boolean;
    claudeHookDelivery?: boolean;
    claudeHookDeliveryMode?: "auto" | "on" | "off";
    terminalChats?: boolean;
    chatClaudeProfiles?: boolean;
    chatMuse?: boolean;
    stampUserWords?: boolean;
    codexWakeIdle?: boolean;
    claudeWakeIdle?: boolean;
    museWakeIdle?: boolean;
    codexHiddenDelivery?: boolean;
    chatReceiptNotices?: boolean;
    chatSocketFallback?: boolean;
    active?: boolean;
    localChats?: number;
    links?: { device: string; ssh: string; chats: number | null; error: string | null; lastOkMs?: number | null; lastErrorMs?: number | null }[];
    activity?: { sentMs?: number; receivedMs?: number; sent?: number; received?: number; lastOutcome?: string | null };
    chats?: NearbyChat[];
    lastError?: string | null;
    device?: string;
  };
}

export interface NearbyShareSource {
  read(): Promise<ShareState>;
  /** Run `run` again and again until the returned stop is called. */
  every(run: () => void, ms: number): () => void;
}

/** The share state, read at once and every three seconds; `load` reads again. A failed read clears it. */
export function useNearbyShareState(source: NearbyShareSource): { state: ShareState | null; load: () => Promise<void> } {
  const [state, setState] = useState<ShareState | null>(null);
  const lifetime = useRef(0);
  const latest = useRef(source);
  latest.current = source;
  const load = useCallback(async () => {
    const startedIn = lifetime.current;
    const next = await latest.current.read().catch(() => null);
    if (lifetime.current === startedIn) setState(next);
  }, []);
  useEffect(() => {
    void load();
    const stop = latest.current.every(() => void load(), 3000);
    return () => {
      lifetime.current++;
      stop();
    };
  }, [load]);
  return { state, load };
}

export function ageText(ms: number): string {
  const secs = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}min`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h`;
  return `${Math.floor(secs / 86400)}d`;
}

export interface NearbyClassNames {
  group?: string;
  rows?: string;
  row?: string;
  sub?: string;
  foot?: string;
  error?: string;
  input?: string;
  nameInput?: string;
  controls?: string;
  status?: string;
  item?: string;
  text?: string;
  control?: string;
  device?: string;
  deviceName?: string;
  nameButton?: string;
  nameText?: string;
  nameEdit?: string;
  forget?: string;
  chats?: string;
  chatsDevice?: string;
  chatsHead?: string;
  chatsList?: string;
  chatsRow?: string;
  /** `-<kind>` is added as a second class. */
  chatsKind?: string;
  chatsName?: string;
  chatsFolder?: string;
  chatsWhen?: string;
  chatsAge?: string;
  /** `-<status>` is added as a second class. */
  chatsStatus?: string;
  chatsInbox?: string;
  chatsMore?: string;
}

const join = (...parts: Array<string | undefined>) => parts.filter(Boolean).join(" ");
const variant = (base: string | undefined, name: string) => join(base, base && `${base}-${name}`);

export interface ChatKinds {
  /** Kinds listed first, in this order; the first two are counted even with none. */
  order: readonly string[];
  name: (kind: string) => string;
  /** Kinds whose rows are never cut to eight. */
  uncut: readonly string[];
}

export interface ChatSettingsLabels {
  off: string;
  offline: string;
  offlineSince: (age: string) => string;
  linkError: (device: string, since: string, error: string) => string;
  linkOk: (age: string) => string;
  linkChats: (chats: number, device: string, ok: string) => string;
  chatsHere: (count: number, word: string) => string;
  chatSingular: string;
  chatPlural: string;
  delivered: string;
  lastMessage: (outcome: string, age: string) => string;
  chatLabel: string;
  chatDesc: string;
  skillLabel: string;
  skillDesc: string;
  skillInstall: string;
  chatListLabel: string;
  ageAgo: (age: string) => string;
  inbox: (unread: number) => string;
  evicted: (count: number) => string;
  moreThreads: (count: number, kind: string) => string;
}

export interface ChatSkillReport {
  dryRun: boolean;
  changes: { target: string; path: string; action: string; note: string }[];
}

/** One row below the chat switch; `write` may reject, and the rejection is shown. */
export type ChatSettingRow =
  | { kind: "switch"; label: string; description: string; checked: boolean; write: (on: boolean) => unknown }
  | { kind: "choice"; label: string; description: string; value: string; options: { value: string; label: string }[]; write: (value: string) => unknown };

function ChatRow({ chat, kinds, labels: t, c }: { chat: NearbyChat; kinds: ChatKinds; labels: ChatSettingsLabels; c: NearbyClassNames }) {
  const cwd = chat.cwd ?? "";
  const folder = cwd.split(/[\\/]/).filter(Boolean).pop() ?? "";
  return (
    <li className={c.chatsRow}>
      <span className={variant(c.chatsKind, chat.kind)}>{kinds.name(chat.kind)}</span>
      <span className={c.chatsName} title={chat.name}>{chat.name}</span>
      <span className={c.chatsFolder} title={cwd || undefined}>{folder}</span>
      <span className={c.chatsWhen}>
        {chat.updatedMs ? <span className={c.chatsAge}>{t.ageAgo(ageText(chat.updatedMs))}</span> : null}
        <span className={variant(c.chatsStatus, chat.status)}>
          {chat.status}{chat.liveness ? ` · ${chat.liveness}` : ""}
        </span>
      </span>
      {chat.local && ((chat.unread ?? 0) > 0 || (chat.evicted ?? 0) > 0) && (
        <span className={c.chatsInbox}>
          {t.inbox(chat.unread ?? 0)}{(chat.evicted ?? 0) > 0 ? t.evicted(chat.evicted ?? 0) : ""}
        </span>
      )}
    </li>
  );
}

export function NearbyChatList({ chats, kinds: k, labels: t, classNames: c = {} }: {
  chats: NearbyChat[];
  kinds: ChatKinds;
  labels: ChatSettingsLabels;
  classNames?: NearbyClassNames;
}) {
  const devices = Array.from(new Set(chats.map((x) => x.device)));
  const ordered = [...devices.filter((d) => chats.some((x) => x.device === d && x.local)), ...devices.filter((d) => !chats.some((x) => x.device === d && x.local))];
  const kinds = [...k.order, ...Array.from(new Set(chats.map((x) => x.kind))).filter((kind) => !k.order.includes(kind))];
  return (
    <div className={c.chats} aria-label={t.chatListLabel}>
      {ordered.map((device) => {
        const here = chats.filter((x) => x.device === device);
        const counts = kinds.map((kind) => ({ kind, rows: here.filter((x) => x.kind === kind) }));
        const headed = counts.filter((g) => g.rows.length > 0 || k.order.slice(0, 2).includes(g.kind));
        return (
          <section key={device} className={c.chatsDevice}>
            <h3 className={c.chatsHead}>{device} <span className={c.sub}>{headed.map((g) => `${g.rows.length} ${k.name(g.kind)}`).join(" · ")}</span></h3>
            <ul className={c.chatsList}>
              {counts.map(({ kind, rows }) => {
                const shown = k.uncut.includes(kind) ? rows : rows.slice(0, 8);
                return (
                  <Fragment key={kind}>
                    {shown.map((x, i) => <ChatRow key={`${kind}-${i}-${x.name}`} chat={x} kinds={k} labels={t} c={c} />)}
                    {rows.length > shown.length && <li className={c.chatsMore}>{t.moreThreads(rows.length - shown.length, k.name(kind))}</li>}
                  </Fragment>
                );
              })}
            </ul>
          </section>
        );
      })}
    </div>
  );
}

export function ChatSettingsRows({ chat, setEnabled, rows, install, targetName, kinds, labels: t, classNames: c = {} }: {
  chat: ShareState["chat"];
  setEnabled: (on: boolean) => unknown;
  rows: ChatSettingRow[];
  install: () => Promise<ChatSkillReport>;
  targetName: (target: string) => string;
  kinds: ChatKinds;
  labels: ChatSettingsLabels;
  classNames?: NearbyClassNames;
}) {
  const enabled = chat?.enabled !== false;
  const [message, setMessage] = useState<string | null>(null);
  const [report, setReport] = useState<ChatSkillReport | null>(null);
  const [busy, setBusy] = useState(false);
  const write = (run: () => unknown) => {
    Promise.resolve(run()).catch((e) => setMessage(String(e)));
  };
  const installSkill = () => {
    setBusy(true);
    setMessage(null);
    install()
      .then((r) => setReport(r))
      .catch((e) => { setReport(null); setMessage(String(e)); })
      .finally(() => setBusy(false));
  };

  let status = "";
  if (!enabled) status = t.off;
  else {
    const local = chat?.localChats ?? 0;
    const links = (chat?.links ?? []).map((l) => {
      if (l.error) {
        const since = l.lastErrorMs ? t.offlineSince(ageText(l.lastErrorMs)) : t.offline;
        return t.linkError(l.device, since, l.error);
      }
      const ok = l.lastOkMs ? t.linkOk(ageText(l.lastOkMs)) : "";
      return t.linkChats(l.chats ?? 0, l.device, ok);
    });
    status = [t.chatsHere(local, local === 1 ? t.chatSingular : t.chatPlural), ...links.map((text) => `${text}.`)].join(" ");
  }

  const activity = chat?.activity;
  const outcome = activity?.sentMs ? t.lastMessage(activity.lastOutcome ?? t.delivered, ageText(activity.sentMs)) : null;

  return (
    <>
      <SettingRow className={c.row} label={t.chatLabel} description={t.chatDesc}>
        <Toggle checked={enabled} onChange={(on) => write(() => setEnabled(on))} label={t.chatLabel} />
      </SettingRow>
      {enabled && rows.map((row) => (
        <SettingRow key={row.label} className={c.row} label={row.label} description={row.description}>
          {row.kind === "switch" ? (
            <Toggle checked={row.checked} onChange={(on) => write(() => row.write(on))} label={row.label} />
          ) : (
            <SegmentedControl label={row.label} value={row.value} options={row.options} onChange={(v) => write(() => row.write(v))} />
          )}
        </SettingRow>
      ))}
      {enabled && (
        <SettingRow className={c.row} label={t.skillLabel} description={t.skillDesc}>
          <Button size="sm" variant="secondary" disabled={busy} onClick={installSkill}>{t.skillInstall}</Button>
        </SettingRow>
      )}
      {report && report.changes.map((x) => (
        <div key={x.target} className={join(c.sub, c.foot)}>
          {targetName(x.target)}: {x.action}. {x.path}
        </div>
      ))}
      {message && <div className={c.error} role="alert">{message}</div>}
      <div className={chat?.lastError ? c.error : join(c.sub, c.foot)} role="status">
        {chat?.lastError ?? status}
      </div>
      {enabled && outcome && <div className={join(c.sub, c.foot)} role="status">{outcome}</div>}
      {enabled && (chat?.chats?.length ?? 0) > 0 && <NearbyChatList chats={chat!.chats!} kinds={kinds} labels={t} classNames={c} />}
    </>
  );
}

export interface TrustLabels {
  devicesTitle: string;
  newDevices: string;
  newDevicesDesc: string;
  optionAllow: string;
  optionAsk: string;
  optionDeny: string;
  noDevices: string;
  unnamedDevice: string;
  proofVerified: string;
  proofVerifiedNote: string;
  proofCallback: string;
  proofCallbackNote: string;
  proofNone: string;
  notVerifiedNote: string;
  kindPhone: string;
  kindComputer: string;
  kindBrowser: string;
  kindTerminal: string;
  kindServer: string;
  kindDevice: string;
  nearbyNow: string;
  lastSeen: (age: string) => string;
  refused: (count: number, word: string) => string;
  timeSingular: string;
  timePlural: string;
  nameDevicePlaceholder: string;
  nameFor: (name: string) => string;
  editHint: string;
  renameFor: (name: string) => string;
  renameHint: string;
  trustFor: (name: string) => string;
  forgetFor: (name: string) => string;
  forgetHint: string;
}

export interface TrustClient {
  setDefault(state: "ask" | "deny"): Promise<unknown>;
  setState(fingerprint: string, state: TrustChoice): Promise<unknown>;
  setLabel(fingerprint: string, label: string): Promise<unknown>;
  forget(fingerprint: string): Promise<unknown>;
}

function proofText(t: TrustLabels, d: TrustDevice): { text: string; note: string } {
  if (d.proof === "certificate") return { text: t.proofVerified, note: t.proofVerifiedNote };
  if (d.proof === "callback") return { text: t.proofCallback, note: t.proofCallbackNote };
  return { text: t.proofNone, note: t.notVerifiedNote };
}

function TrustRow({ d, client, run, editIcon, forgetIcon, labels: t, c }: {
  d: TrustDevice;
  client: TrustClient;
  run: (action: () => Promise<unknown>) => void;
  editIcon: ReactNode;
  forgetIcon: ReactNode;
  labels: TrustLabels;
  c: NearbyClassNames;
}) {
  const [editing, setEditing] = useState(false);
  const [draft, setDraft] = useState(d.label);
  const cancelled = useRef(false);
  useEffect(() => { if (!editing) setDraft(d.label); }, [d.label, editing]);
  const name = d.label || d.alias || t.unnamedDevice;
  const proof = proofText(t, d);
  const commit = () => {
    if (cancelled.current) { cancelled.current = false; return; }
    const next = draft.trim();
    if (next !== d.label) run(() => client.setLabel(d.fingerprint, next));
    setEditing(false);
  };
  const kindNames: Record<string, string> = {
    mobile: t.kindPhone,
    desktop: t.kindComputer,
    web: t.kindBrowser,
    headless: t.kindTerminal,
    server: t.kindServer,
  };
  const what = [d.kind ? kindNames[d.kind] ?? t.kindDevice : null, d.model].filter(Boolean).join(" · ");
  const when = d.present ? t.nearbyNow : t.lastSeen(ageText(d.lastSeenMs));
  const refused = d.refused > 0 ? t.refused(d.refused, d.refused === 1 ? t.timeSingular : t.timePlural) : null;
  return (
    <div className={c.device} data-device={d.fingerprint}>
      <div className={c.text}>
        <div className={c.deviceName}>
          {editing ? (
            <Input
              className={c.nameEdit}
              autoFocus
              value={draft}
              placeholder={d.alias || t.nameDevicePlaceholder}
              onChange={(e) => setDraft(e.target.value)}
              onFocus={(e) => e.target.select()}
              onBlur={commit}
              onKeyDown={(e) => {
                if (e.key === "Enter") (e.target as HTMLInputElement).blur();
                if (e.key === "Escape") { cancelled.current = true; setDraft(d.label); setEditing(false); }
              }}
              aria-label={t.nameFor(name)}
              title={t.editHint}
            />
          ) : (
            <Button variant="ghost" className={c.nameButton} onClick={() => setEditing(true)}
              aria-label={t.renameFor(name)} title={t.renameHint}>
              <span className={c.nameText}>{name}</span>
              {editIcon}
            </Button>
          )}
          <span className={variant(c.status, d.proof === "certificate" ? "granted" : "unknown")} title={proof.note}>
            {proof.text}
          </span>
        </div>
        <div className={c.sub}>
          {[what, when, refused].filter(Boolean).join(" · ")}
        </div>
        {!d.verified && d.state === "allow" && <div className={c.sub}>{t.notVerifiedNote}</div>}
      </div>
      <div className={c.control}>
        <span className={c.controls}>
          <SegmentedControl
            label={t.trustFor(name)}
            value={d.state}
            options={[{ value: "allow", label: t.optionAllow }, { value: "ask", label: t.optionAsk }, { value: "deny", label: t.optionDeny }]}
            onChange={(v) => run(() => client.setState(d.fingerprint, v as TrustChoice))}
          />
          {!d.present && (
            <IconButton className={c.forget} label={t.forgetFor(name)}
              onClick={() => run(() => client.forget(d.fingerprint))}
              title={t.forgetHint}>
              {forgetIcon}
            </IconButton>
          )}
        </span>
      </div>
    </div>
  );
}

export function TrustedDevicesGroup({ share, client, editIcon, forgetIcon, labels: t, classNames: c = {} }: {
  share: ShareState;
  client: TrustClient;
  editIcon: ReactNode;
  forgetIcon: ReactNode;
  labels: TrustLabels;
  classNames?: NearbyClassNames;
}) {
  const trust = share.trust;
  const [message, setMessage] = useState<string | null>(null);
  const run = (action: () => Promise<unknown>) => {
    setMessage(null);
    action().catch((e) => setMessage(String(e)));
  };
  if (!trust) return null;
  const devices = [...trust.devices].sort((a, b) =>
    Number(b.present) - Number(a.present) || b.lastSeenMs - a.lastSeenMs);
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.devicesTitle}>
      <SettingRow className={c.row} label={t.newDevices} description={t.newDevicesDesc}>
        <SegmentedControl
          label={t.newDevices}
          value={trust.defaultState}
          options={[{ value: "ask", label: t.optionAsk }, { value: "deny", label: t.optionDeny }]}
          onChange={(v) => run(() => client.setDefault(v as "ask" | "deny"))}
        />
      </SettingRow>
      {devices.length === 0 && <div className={join(c.sub, c.foot)}>{t.noDevices}</div>}
      {devices.map((d) => <TrustRow key={d.fingerprint} d={d} client={client} run={run} editIcon={editIcon} forgetIcon={forgetIcon} labels={t} c={c} />)}
      {message && <div className={c.error} role="alert">{message}</div>}
    </SettingsGroup>
  );
}

export function FailedSendsGroup({ share, retry, dismiss, labels: t, classNames: c = {} }: {
  share: ShareState;
  retry: (id: string) => Promise<unknown>;
  dismiss: (id: string) => Promise<unknown>;
  labels: { failedTitle: string; toPeer: (peer: string) => string; sendNotFinished: string; retry: string; dismiss: string };
  classNames?: NearbyClassNames;
}) {
  const failed = (share.transfers ?? []).filter((x) => x.retryable);
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  if (failed.length === 0) return null;
  const run = (action: (id: string) => Promise<unknown>, id: string) => {
    setMessage(null);
    setBusy(id);
    action(id)
      .catch((e) => setMessage(String(e)))
      .finally(() => setBusy(null));
  };
  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.failedTitle}>
      {failed.map((x) => (
        <SettingRow key={x.id} className={c.row} label={t.toPeer(x.peer)} description={x.error ?? t.sendNotFinished}>
          <span className={c.controls}>
            <Button size="sm" variant="secondary" disabled={busy === x.id} onClick={() => run(retry, x.id)}>{t.retry}</Button>
            <Button size="sm" variant="ghost" disabled={busy === x.id} onClick={() => run(dismiss, x.id)}>{t.dismiss}</Button>
          </span>
        </SettingRow>
      ))}
      {message && <div className={c.error} role="alert">{message}</div>}
    </SettingsGroup>
  );
}

export interface LocalNetworkLabels {
  statusOff: string;
  needsApproval: string;
  granted: string;
  checking: string;
}

/** The permission the system gives nearby sharing, as one row in a permission list. */
export function LocalNetworkStatusRow({ nearby, localNetwork, title, description, openLabel, open, needs, labels: t, classNames: c = {} }: {
  nearby: boolean;
  localNetwork: ShareState["localNetwork"] | undefined;
  title: string;
  description: string;
  openLabel: string;
  open: () => unknown;
  needs?: ReactNode;
  labels: LocalNetworkLabels;
  classNames?: NearbyClassNames;
}) {
  const blocked = nearby && localNetwork === "blocked";
  const granted = nearby && localNetwork === "granted";
  const status = !nearby ? "off" : blocked ? "needsApproval" : granted ? "granted" : "unknown";
  const text = !nearby ? t.statusOff : blocked ? t.needsApproval : granted ? t.granted : t.checking;
  return (
    <div className={c.item}>
      <div className={c.row}>
        <div className={c.text}>
          <strong>{title}</strong>
          <div className={c.sub}>{description}</div>
        </div>
        <div className={c.control}>
          <span className={c.controls}>
            <span className={variant(c.status, status)}>{text}</span>
            <Button size="sm" variant="secondary" disabled={granted} onClick={() => void open()}>{openLabel}</Button>
          </span>
        </div>
      </div>
      {needs}
    </div>
  );
}

export interface NearbyShareLabels {
  off: string;
  starting: string;
  noNearby: string;
  nearbyCount: (count: number) => string;
  visibleAs: (alias: string, what: string) => string;
  nearbySharing: string;
  sendReceiveLabel: string;
  deviceNameLabel: string;
  saveTo: string;
  downloads: string;
  choose: string;
  useDownloads: string;
}

export function NearbySharingGroup({ s, set, share, chooseFolder, sendReceiveDescription, deviceNameDescription, thisDevice, children, labels: t, classNames: c = {} }: {
  s: Record<string, unknown>;
  set: (key: string, value: unknown) => void;
  share: ShareState | null;
  chooseFolder: () => Promise<string | null>;
  sendReceiveDescription: string;
  deviceNameDescription: string;
  /** Shown as the device name until the host publishes one. */
  thisDevice: string;
  /** Rows after the sharing rows, shown while sharing is on. */
  children?: ReactNode;
  labels: NearbyShareLabels;
  classNames?: NearbyClassNames;
}) {
  const enabled = s.nearbyEnabled !== false;
  const stored = typeof s.nearbyAlias === "string" ? s.nearbyAlias : "";
  const [alias, setAlias] = useState(stored);
  useEffect(() => setAlias(stored), [stored]);
  const folder = typeof s.nearbySaveFolder === "string" ? s.nearbySaveFolder : "";

  const commitAlias = () => {
    if (alias.trim() !== stored.trim()) set("nearbyAlias", alias.trim());
  };
  const choose = () => {
    chooseFolder()
      .then((picked) => { if (picked) set("nearbySaveFolder", picked); })
      .catch(() => undefined);
  };

  let status = "";
  if (!enabled) status = t.off;
  else if (!share) status = t.starting;
  else if (share.error) status = share.error;
  else if (share.running) {
    const count = share.devices.length;
    status = t.visibleAs(share.alias ?? "", count === 0 ? t.noNearby : t.nearbyCount(count));
  }

  return (
    <SettingsGroup hideWhenEmpty headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.nearbySharing}>
      <SettingRow className={c.row} label={t.sendReceiveLabel} description={sendReceiveDescription}>
        <Toggle checked={enabled} onChange={(v) => set("nearbyEnabled", v)} label={t.nearbySharing} />
      </SettingRow>
      {enabled && (
        <>
          <SettingRow className={c.row} label={t.deviceNameLabel} description={deviceNameDescription}>
            <Input
              className={c.nameInput}
              value={alias}
              placeholder={share?.alias ?? thisDevice}
              onChange={(e) => setAlias(e.target.value)}
              onBlur={commitAlias}
              onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }}
              aria-label={t.deviceNameLabel}
            />
          </SettingRow>
          <SettingRow className={c.row} label={t.saveTo} description={folder || t.downloads}>
            <span className={c.controls}>
              <Button size="sm" variant="secondary" onClick={choose}>{t.choose}</Button>
              {folder && <Button size="sm" variant="ghost" onClick={() => set("nearbySaveFolder", "")}>{t.useDownloads}</Button>}
            </span>
          </SettingRow>
          {children}
        </>
      )}
      <div className={share?.error ? c.error : join(c.sub, c.foot)} role={share?.error ? "alert" : "status"}>{status}</div>
      {enabled && share?.warnings.map((w) => <div key={w} className={join(c.sub, c.foot)}>{w}</div>)}
    </SettingsGroup>
  );
}
