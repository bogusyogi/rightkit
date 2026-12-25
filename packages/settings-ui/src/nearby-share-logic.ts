// The nearby-sharing logic of a desktop host: the share state and its polling clock, the age of a moment, the status
// lines of the agent-chat rows, the grouping of the chats seen, the order and wording facts of the trust list and of
// the local-network permission. The host owns the commands, the polling source, the chat kinds and every word; the page
// that draws these lives in the host.
import { useCallback, useEffect, useRef, useState } from "react";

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

export interface ChatSkillReport {
  dryRun: boolean;
  changes: { target: string; path: string; action: string; note: string }[];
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

/** One command of a row at a time: `busy` is the id of the row it runs for, `message` why the last one failed. */
export function useRowCommand() {
  const [message, setMessage] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const run = (work: () => Promise<unknown>, id: string | null = null) => {
    setMessage(null);
    setBusy(id);
    work()
      .catch((e: unknown) => setMessage(String(e)))
      .finally(() => setBusy(null));
  };
  return { message, busy, run };
}

/** The agent-chat rows: `send` reports a switch the host refused, `install` installs the skill and keeps its report. */
export function useChatSettings(installSkill: () => Promise<ChatSkillReport>) {
  const [message, setMessage] = useState<string | null>(null);
  const [report, setReport] = useState<ChatSkillReport | null>(null);
  const [busy, setBusy] = useState(false);
  const send = (work: Promise<unknown>) => void work.catch((e: unknown) => setMessage(String(e)));
  const install = () => {
    setBusy(true);
    setMessage(null);
    installSkill()
      .then(setReport)
      .catch((e: unknown) => {
        setReport(null);
        setMessage(String(e));
      })
      .finally(() => setBusy(false));
  };
  return { message, report, busy, send, install };
}

/** The sends that failed and can be tried again. */
export const failedSends = (share: ShareState): NonNullable<ShareState["transfers"]> => (share.transfers ?? []).filter((x) => x.retryable);

/** The whole seconds, minutes, hours or days since `ms`, short: `12s`, `3min`, `2h`, `4d`. */
export function ageText(ms: number): string {
  const secs = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (secs < 60) return `${secs}s`;
  if (secs < 3600) return `${Math.floor(secs / 60)}min`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h`;
  return `${Math.floor(secs / 86400)}d`;
}

/** The last path part of a chat's folder, or nothing. */
export function chatFolder(cwd: string | undefined): string {
  return (cwd ?? "").split(/[\\/]/).filter(Boolean).pop() ?? "";
}

/** True when a local chat has unread messages or evicted ones to show. */
export function hasChatInbox(chat: NearbyChat): boolean {
  return chat.local && ((chat.unread ?? 0) > 0 || (chat.evicted ?? 0) > 0);
}

export interface ChatStatusLabels {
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
}

/** The status line of the agent-chat rows: the local chats and each link, or the word for off. */
export function chatStatusText(chat: ShareState["chat"], t: ChatStatusLabels): string {
  if (chat?.enabled === false) return t.off;
  const local = chat?.localChats ?? 0;
  const links = (chat?.links ?? []).map((l) => {
    if (l.error) {
      const since = l.lastErrorMs ? t.offlineSince(ageText(l.lastErrorMs)) : t.offline;
      return t.linkError(l.device, since, l.error);
    }
    const ok = l.lastOkMs ? t.linkOk(ageText(l.lastOkMs)) : "";
    return t.linkChats(l.chats ?? 0, l.device, ok);
  });
  return [t.chatsHere(local, local === 1 ? t.chatSingular : t.chatPlural), ...links.map((text) => `${text}.`)].join(" ");
}

/** The line about the last message sent, or null when none was sent. */
export function chatOutcomeText(chat: ShareState["chat"], t: Pick<ChatStatusLabels, "delivered" | "lastMessage">): string | null {
  const activity = chat?.activity;
  return activity?.sentMs ? t.lastMessage(activity.lastOutcome ?? t.delivered, ageText(activity.sentMs)) : null;
}

export interface ChatKinds {
  /** Kinds listed first, in this order; the first two are counted even with none. */
  order: readonly string[];
  name: (kind: string) => string;
  /** Kinds whose rows are never cut to eight. */
  uncut: readonly string[];
}

export interface ChatSection {
  kind: string;
  name: string;
  shown: NearbyChat[];
  /** Rows cut from the list; zero when all are shown. */
  hidden: number;
}

export interface ChatDeviceGroup {
  device: string;
  /** The count of each kind on this device, as one line. */
  head: string;
  sections: ChatSection[];
}

/** The chats seen, grouped by device (devices with a local chat first) and then by kind, each kind cut to eight unless uncut. */
export function groupChats(chats: NearbyChat[], kinds: ChatKinds): ChatDeviceGroup[] {
  const devices = Array.from(new Set(chats.map((x) => x.device)));
  const ordered = [...devices.filter((d) => chats.some((x) => x.device === d && x.local)), ...devices.filter((d) => !chats.some((x) => x.device === d && x.local))];
  const order = [...kinds.order, ...Array.from(new Set(chats.map((x) => x.kind))).filter((kind) => !kinds.order.includes(kind))];
  return ordered.map((device) => {
    const here = chats.filter((x) => x.device === device);
    const counts = order.map((kind) => ({ kind, rows: here.filter((x) => x.kind === kind) }));
    const headed = counts.filter((g) => g.rows.length > 0 || kinds.order.slice(0, 2).includes(g.kind));
    return {
      device,
      head: headed.map((g) => `${g.rows.length} ${kinds.name(g.kind)}`).join(" · "),
      sections: counts.map(({ kind, rows }) => {
        const shown = kinds.uncut.includes(kind) ? rows : rows.slice(0, 8);
        return { kind, name: kinds.name(kind), shown, hidden: rows.length - shown.length };
      }),
    };
  });
}

/** The trusted devices in the order they are listed: those present now first, then the latest seen. */
export function trustOrder(devices: TrustDevice[]): TrustDevice[] {
  return [...devices].sort((a, b) => Number(b.present) - Number(a.present) || b.lastSeenMs - a.lastSeenMs);
}

export interface TrustFactLabels {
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
}

export interface TrustRowFacts {
  name: string;
  proof: { text: string; note: string };
  /** `granted` for a certificate, `unknown` for the other proofs. */
  proofStatus: "granted" | "unknown";
  /** The kind and model, joined; empty when neither is known. */
  what: string;
  when: string;
  refused: string | null;
  unverified: boolean;
  canForget: boolean;
}

/** The name, proof, kind, last seen and refusals of one trusted device, as the row shows them. */
export function trustRowFacts(d: TrustDevice, t: TrustFactLabels): TrustRowFacts {
  const name = d.label || d.alias || t.unnamedDevice;
  const proof = d.proof === "certificate"
    ? { text: t.proofVerified, note: t.proofVerifiedNote }
    : d.proof === "callback"
      ? { text: t.proofCallback, note: t.proofCallbackNote }
      : { text: t.proofNone, note: t.notVerifiedNote };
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
  return {
    name, proof, proofStatus: d.proof === "certificate" ? "granted" : "unknown", what, when, refused,
    /** Allowed although nothing proved which device it is. */
    unverified: !d.verified && d.state === "allow",
    /** Only a device that is not nearby can be forgotten. */
    canForget: !d.present,
  };
}

export interface SharingStatusLabels {
  off: string;
  starting: string;
  noNearby: string;
  nearbyCount: (count: number) => string;
  visibleAs: (alias: string, what: string) => string;
}

/** The status line under the sharing rows: off, starting, the error, or the name and the count of devices in sight. */
export function sharingStatus(enabled: boolean, share: ShareState | null, t: SharingStatusLabels): string {
  if (!enabled) return t.off;
  if (!share) return t.starting;
  if (share.error) return share.error;
  if (share.running) {
    const count = share.devices.length;
    return t.visibleAs(share.alias ?? "", count === 0 ? t.noNearby : t.nearbyCount(count));
  }
  return "";
}

export interface LocalNetworkLabels {
  statusOff: string;
  needsApproval: string;
  granted: string;
  checking: string;
}

/** The permission status of the local network, as the row shows it; `granted` disables the open button. */
export function localNetworkStatus(nearby: boolean, localNetwork: ShareState["localNetwork"] | undefined, t: LocalNetworkLabels): { status: "off" | "needsApproval" | "granted" | "unknown"; text: string; granted: boolean } {
  const blocked = nearby && localNetwork === "blocked";
  const granted = nearby && localNetwork === "granted";
  const status = !nearby ? "off" : blocked ? "needsApproval" : granted ? "granted" : "unknown";
  const text = !nearby ? t.statusOff : blocked ? t.needsApproval : granted ? t.granted : t.checking;
  return { status, text, granted };
}

export type ChatSwitch =
  | "enabled" | "terminalChats" | "chatClaudeProfiles" | "chatMuse" | "stampUserWords" | "codexWakeIdle"
  | "claudeWakeIdle" | "codexHiddenDelivery" | "chatReceiptNotices" | "chatSocketFallback";

/** A chat switch reads on until the hub says it is off. */
export const chatSwitchOn = (chat: ShareState["chat"], name: ChatSwitch): boolean => chat?.[name] !== false;

/** Which chat switches a platform has: the socket fallback exists only where there are Unix sockets. */
export const chatSwitchOffered = (name: ChatSwitch, platform: string): boolean => name !== "chatSocketFallback" || platform !== "windows";

/** How hook delivery is chosen while none is stored. */
export const hookDeliveryMode = (chat: ShareState["chat"]): "auto" | "on" | "off" => chat?.claudeHookDeliveryMode ?? "auto";
