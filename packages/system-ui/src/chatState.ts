// Chats on this computer and the linked ones: the status and the chats the host reads, the selection and draft kept
// between visits, sending a message and its receipt, and linking and unlinking computers over SSH. The host owns the
// commands and the keys the chat and draft are kept under; the screen owns the words, the markup and the icons.
import { useCallback, useEffect, useRef, useState, type Dispatch, type KeyboardEvent, type SetStateAction } from "react";
import { readKept, writeKept } from "@rightkit/react-shell";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

export interface ChatLink {
  device: string;
  ssh: string;
  online: boolean;
  lastOkMs: number | null;
  lastErrorMs: number | null;
  lastError: string | null;
}

export interface ChatStatus {
  enabled: boolean;
  hubRunning: boolean;
  device: string;
  chatsHere: number;
  links: ChatLink[];
}

export interface ChatPeer {
  id: string;
  name: string;
  display: string;
  device: string;
  local: boolean;
  kind: string;
  state: string;
  liveness: string;
  updatedMs: number | null;
  folder: string;
  account: string;
}

export interface ChatReceipt {
  msgId: string;
  chat: string;
  state: string;
  detail: string;
}

export interface ChatMessage {
  id: string;
  chat: string;
  from: string;
  body: string;
  receivedMs: number;
}

export interface ChatInbox {
  messages: ChatMessage[];
  evicted: number;
}

/** The inbox without its messages; `generation` changes when the unread ones may have. */
export interface ChatSummary {
  generation: string;
  unread: number;
  evicted: number;
}

/** One page of the unread messages, newest first; `next` asks for the older ones. */
export interface ChatInboxPage {
  messages: ChatMessage[];
  evicted: number;
  total: number;
  next: string | null;
}

/** What later became of a sent message. */
export interface ChatReceiptUpdate {
  seq: number;
  msgId: string;
  state: string;
  detail: string;
  by: string;
}

export interface ChatLinked {
  device: string;
  ssh: string;
  chats: number;
  theirName: string;
}

export interface ChatClient {
  status(): Promise<ChatStatus>;
  inbox(): Promise<ChatInbox>;
  peers(): Promise<ChatPeer[]>;
  send(target: string, text: string): Promise<ChatReceipt>;
  link(device: string, sshHost: string, remoteBinary: string | null): Promise<ChatLinked>;
  unlink(device: string): Promise<unknown>;
  /** Without it the unread count is known only while the inbox is open. */
  summary?(): Promise<ChatSummary>;
  /** Without it the open inbox is read whole with `inbox`. */
  inboxPage?(before: string | null, limit: number): Promise<ChatInboxPage>;
  /** Without it `receiptUpdate` stays null. */
  receipts?(after: number): Promise<{ updates: ChatReceiptUpdate[]; cursor: number }>;
}

/** How many messages one inbox page asks for, and the most one read asks for. */
const PAGE = 50;
const PAGE_CAP = 500;

/** The receipt states that mean the chat has taken the message. */
const TOOK_IT = new Set(["delivered", "sent", "queued", "held"]);

// A send outlives the screen that started it, so what is on its way is known to every screen that keeps its drafts
// under the same key, and its answer reaches the ones open when it comes.
type SettledSend = (key: string, text: string, result: ChatSend) => void;
const onTheirWay = new Set<string>();
const screens = new Set<SettledSend>();

export type ChatAgeUnit = "seconds" | "minutes" | "hours" | "days";

/** How long ago a moment was, in the largest whole unit that fits; never negative. */
export function chatAge(ms: number, now: number): { unit: ChatAgeUnit; count: number } {
  const secs = Math.max(0, Math.floor((now - ms) / 1000));
  if (secs < 60) return { unit: "seconds", count: secs };
  if (secs < 3600) return { unit: "minutes", count: Math.floor(secs / 60) };
  if (secs < 86400) return { unit: "hours", count: Math.floor(secs / 3600) };
  return { unit: "days", count: Math.floor(secs / 86400) };
}

/** How a link reads: whether it answers now, how long ago it last did, and why it does not. */
export function linkReading(link: ChatLink, now: number): { online: boolean; reached: { unit: ChatAgeUnit; count: number } | null; problem: string | null } {
  return {
    online: link.online,
    reached: link.lastOkMs ? chatAge(link.lastOkMs, now) : null,
    problem: link.online ? null : link.lastError || null,
  };
}

/** What the status line says: not read yet, chat switched off, or the chats here and whether the host's hub is down. */
export function chatStatusReading(status: ChatStatus | null): { kind: "reading" } | { kind: "off" } | { kind: "on"; chatsHere: number; device: string; hubDown: boolean; links: ChatLink[] } {
  if (!status) return { kind: "reading" };
  if (!status.enabled) return { kind: "off" };
  return { kind: "on", chatsHere: status.chatsHere, device: status.device, hubDown: !status.hubRunning, links: status.links };
}

/** The chats grouped by computer; the computer this one is on comes first. */
export function groupByDevice(chats: ChatPeer[]): [string, ChatPeer[]][] {
  const groups = new Map<string, ChatPeer[]>();
  for (const chat of chats) {
    const rows = groups.get(chat.device) ?? [];
    rows.push(chat);
    groups.set(chat.device, rows);
  }
  const isLocal = (rows: ChatPeer[]) => (rows.some((p) => p.local) ? 1 : 0);
  return Array.from(groups.entries()).sort(([, a], [, b]) => isLocal(b) - isLocal(a));
}

/** The chats a search matches by name, account, computer, kind, folder or state. */
export function filterChats(chats: ChatPeer[], query: string): ChatPeer[] {
  const q = query.trim().toLowerCase();
  return q
    ? chats.filter((p) => [p.name, p.account, p.device, p.kind, p.folder, p.state].join(" ").toLowerCase().includes(q))
    : chats;
}

/** The last link action, for the screen to word. */
export type ChatLinkResult = { kind: "linked"; value: ChatLinked } | { kind: "unlinked"; device: string };

export interface ChatState {
  status: ChatStatus | null;
  liveError: string | null;
  inbox: ChatInbox | null;
  inboxCount: number;
  inboxOpen: boolean;
  setInboxOpen: Dispatch<SetStateAction<boolean>>;
  peers: ChatPeer[] | null;
  peersError: string | null;
  query: string;
  setQuery: Dispatch<SetStateAction<string>>;
  list: ChatPeer[];
  visible: ChatPeer[];
  groups: [string, ChatPeer[]][];
  selectedId: string | null;
  setSelectedId: Dispatch<SetStateAction<string | null>>;
  chosen: ChatPeer | null;
  draft: string;
  setDraft: Dispatch<SetStateAction<string>>;
  canSend: boolean;
  sending: boolean;
  send: () => void;
  /** The newest later word on `receipt`'s message, such as "picked-up". */
  receiptUpdate: ChatReceiptUpdate | null;
  /** Whether older unread messages wait behind the ones in `inbox`. */
  inboxMore: boolean;
  loadMoreInbox: () => void;
  onDraftKey: (e: KeyboardEvent<HTMLTextAreaElement>) => void;
  receipt: ChatReceipt | null;
  sendError: string | null;
  linkDevice: string;
  setLinkDevice: Dispatch<SetStateAction<string>>;
  linkSsh: string;
  setLinkSsh: Dispatch<SetStateAction<string>>;
  linkBinary: string;
  setLinkBinary: Dispatch<SetStateAction<string>>;
  canLink: boolean;
  linking: boolean;
  linkComputer: () => void;
  linkResult: ChatLinkResult | null;
  linkError: string | null;
  unlinking: string | null;
  setUnlinking: Dispatch<SetStateAction<string | null>>;
  unlink: (device: string) => void;
}

/** What became of the last message to one chat. */
interface ChatSend {
  sending: boolean;
  receipt?: ChatReceipt;
  error?: string;
}

/** What is typed for one chat. Every change is a new revision, also one that brings the same words back. */
interface ChatDraft {
  text: string;
  revision: number;
}

/**
 * One read at a time. A timer's tick while it runs is dropped. An ask that must not be (`queue`: something changed)
 * is answered by one more read after it.
 */
function useSingleFlight(): (read: () => Promise<unknown>, queue?: boolean) => void {
  const busy = useRef(false);
  const again = useRef<(() => Promise<unknown>) | null>(null);
  const run = useCallback((read: () => Promise<unknown>, queue = false) => {
    if (busy.current) {
      if (queue) again.current = read;
      return;
    }
    busy.current = true;
    void read().finally(() => {
      busy.current = false;
      const next = again.current;
      again.current = null;
      if (next) run(next);
    });
  }, []);
  return run;
}

/** The chat screen's state: the status, the chats and the inbox it reads, the selected chat and its draft, and linking. */
export function useChatState({ client, keptChatKey, keptDraftKey }: {
  client: ChatClient;
  keptChatKey: string;
  keptDraftKey: string;
}): ChatState {
  const [status, setStatus] = useState<ChatStatus | null>(null);
  const [liveError, setLiveError] = useState<string | null>(null);
  const [summary, setSummary] = useState<ChatSummary | null>(null);
  const [summaryError, setSummaryError] = useState<string | null>(null);
  const [loaded, setLoaded] = useState<ChatInboxPage | null>(null);
  const [inboxError, setInboxError] = useState<string | null>(null);
  const [updates, setUpdates] = useState<Record<string, ChatReceiptUpdate>>({});
  const [inboxOpen, setInboxOpen] = useState(false);
  const [peers, setPeers] = useState<ChatPeer[] | null>(null);
  const [peersError, setPeersError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(() => readKept(keptChatKey));
  const draftKey = (id: string) => `${keptDraftKey}:${id}`;
  const [drafts, setDrafts] = useState<Record<string, ChatDraft>>(() => {
    // A draft kept before each chat had its own belongs to the chat that was selected.
    const text = readKept(keptDraftKey);
    return selectedId && text && !readKept(draftKey(selectedId)) ? { [selectedId]: { text, revision: 0 } } : {};
  });
  const draftOf = (all: Record<string, ChatDraft>, id: string): ChatDraft =>
    all[id] ?? { text: readKept(draftKey(id)) ?? "", revision: 0 };
  const [sends, setSends] = useState<Record<string, ChatSend>>({});
  const [linkDevice, setLinkDevice] = useState("");
  const [linkSsh, setLinkSsh] = useState("");
  const [linkBinary, setLinkBinary] = useState("");
  const [linking, setLinking] = useState(false);
  const [linkResult, setLinkResult] = useState<ChatLinkResult | null>(null);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [unlinking, setUnlinking] = useState<string | null>(null);

  const onSettled = useRef<SettledSend>(() => {});
  onSettled.current = (key, text, result) => {
    if (!key.startsWith(draftKey(""))) return;
    const id = key.slice(draftKey("").length);
    setSends((all) => ({ ...all, [id]: result }));
    if (!result.receipt || !TOOK_IT.has(result.receipt.state)) return;
    setDrafts((all) => {
      const kept = all[id];
      return !kept || kept.text === text ? { ...all, [id]: { text: "", revision: (kept?.revision ?? 0) + 1 } } : all;
    });
  };
  useEffect(() => {
    const screen: SettledSend = (key, text, result) => onSettled.current(key, text, result);
    screens.add(screen);
    return () => {
      screens.delete(screen);
    };
  }, []);

  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const statusRead = useSingleFlight();
  const summaryRead = useSingleFlight();
  const peersRead = useSingleFlight();
  const inboxRead = useSingleFlight();
  const receiptsRead = useSingleFlight();

  const refreshStatus = useCallback((queue = false) => statusRead(() => client.status()
    .then((value) => {
      if (!alive.current) return;
      setStatus(value);
      setLiveError(null);
    })
    .catch((e) => {
      if (alive.current) setLiveError(String(e));
    }), queue), [client, statusRead]);

  const refreshPeers = useCallback((queue = false) => peersRead(() => client.peers()
    .then((list) => {
      if (!alive.current) return;
      setPeers(list);
      setPeersError(null);
    })
    .catch((e) => {
      if (alive.current) setPeersError(String(e));
    }), queue), [client, peersRead]);

  // Message bodies are read only while the inbox is open. What it shows is dropped when it closes, and `opening`
  // keeps the answer to a read from before then out of the next time.
  const open = useRef(false);
  const opening = useRef(0);
  const wanted = useRef(PAGE);
  const shownNext = useRef<string | null>(null);
  const refreshInbox = useCallback((queue = false) => inboxRead(async () => {
    if (!open.current) return;
    const mine = opening.current;
    try {
      const value = client.inboxPage
        ? await client.inboxPage(null, Math.min(wanted.current, PAGE_CAP))
        : await client.inbox().then((all) => ({ ...all, total: all.messages.length, next: null }));
      if (!alive.current || mine !== opening.current) return;
      shownNext.current = value.next;
      setLoaded(value);
      setInboxError(null);
    } catch (e) {
      if (alive.current && mine === opening.current) setInboxError(String(e));
    }
  }, queue), [client, inboxRead]);

  const loadMoreInbox = useCallback(() => {
    if (!open.current || !shownNext.current) return;
    wanted.current = Math.min(wanted.current + PAGE, PAGE_CAP);
    refreshInbox(true);
  }, [refreshInbox]);

  const generation = useRef<string | null>(null);
  const refreshSummary = useCallback((queue = false) => summaryRead(async () => {
    if (!client.summary) return;
    try {
      const value = await client.summary();
      if (!alive.current) return;
      setSummary(value);
      setSummaryError(null);
      const changed = generation.current !== null && generation.current !== value.generation;
      generation.current = value.generation;
      if (changed) refreshInbox(true);
    } catch (e) {
      if (alive.current) setSummaryError(String(e));
    }
  }, queue), [client, summaryRead, refreshInbox]);

  const receiptCursor = useRef(0);
  const refreshReceipts = useCallback(() => receiptsRead(async () => {
    if (!client.receipts) return;
    // A failed read says nothing: the next one asks from the same place.
    const value = await client.receipts(receiptCursor.current).catch(() => null);
    if (!value || !alive.current) return;
    receiptCursor.current = value.cursor;
    if (value.updates.length === 0) return;
    setUpdates((all) => {
      const next = { ...all };
      for (const update of value.updates) next[update.msgId] = update;
      return next;
    });
  }), [client, receiptsRead]);

  const refreshLive = useCallback((queue = false) => {
    refreshStatus(queue);
    refreshSummary(queue);
    refreshReceipts();
  }, [refreshStatus, refreshSummary, refreshReceipts]);

  useEffect(() => {
    refreshLive();
    const timer = visibleInterval(refreshLive, 3000);
    return () => clearVisibleInterval(timer);
  }, [refreshLive]);

  useEffect(() => {
    refreshPeers();
    const timer = visibleInterval(refreshPeers, 30000);
    return () => clearVisibleInterval(timer);
  }, [refreshPeers]);

  // The slow fallback for what a generation does not show, and the only refresh for a host without `summary`.
  useEffect(() => {
    open.current = inboxOpen;
    if (!inboxOpen) return;
    refreshInbox(true);
    const timer = visibleInterval(refreshInbox, 30000);
    return () => {
      clearVisibleInterval(timer);
      open.current = false;
      opening.current += 1;
      wanted.current = PAGE;
      shownNext.current = null;
      setLoaded(null);
      setInboxError(null);
    };
  }, [inboxOpen, refreshInbox]);

  const list = peers ?? [];
  const visible = filterChats(list, query);
  useEffect(() => writeKept(keptChatKey, selectedId), [keptChatKey, selectedId]);
  useEffect(() => {
    for (const [id, kept] of Object.entries(drafts)) writeKept(`${keptDraftKey}:${id}`, kept.text);
    const shared = readKept(keptDraftKey);
    if (shared && Object.values(drafts).some((kept) => kept.text === shared)) writeKept(keptDraftKey, null);
  }, [keptDraftKey, drafts]);
  const draft = selectedId ? draftOf(drafts, selectedId).text : "";
  const setDraft: ChatState["setDraft"] = (next) => {
    if (!selectedId) return;
    setDrafts((all) => {
      const last = draftOf(all, selectedId);
      return { ...all, [selectedId]: { text: typeof next === "function" ? next(last.text) : next, revision: last.revision + 1 } };
    });
  };
  const chosen = list.find((p) => p.id === selectedId) ?? null;
  const lastSend = selectedId ? sends[selectedId] : undefined;
  const sending = lastSend?.sending ?? (selectedId !== null && onTheirWay.has(draftKey(selectedId)));
  const canSend = chosen !== null && draft.trim() !== "" && !sending;

  const send = () => {
    if (!chosen || !canSend) return;
    const to = chosen.id;
    const { text, revision } = draftOf(drafts, to);
    const key = draftKey(to);
    const settle = (result: ChatSend) => {
      onTheirWay.delete(key);
      if (alive.current) {
        setSends((current) => ({ ...current, [to]: result }));
        return;
      }
      if (result.receipt && TOOK_IT.has(result.receipt.state) && readKept(key) === text) writeKept(key, null);
      for (const screen of screens) screen(key, text, result);
    };
    onTheirWay.add(key);
    setSends((current) => ({ ...current, [to]: { sending: true } }));
    client.send(to, text)
      .then((value) => {
        settle({ sending: false, receipt: value });
        // Only what was sent goes: words typed since then stay, the same words too.
        if (alive.current && TOOK_IT.has(value.state)) {
          setDrafts((all) => (draftOf(all, to).revision === revision ? { ...all, [to]: { text: "", revision: revision + 1 } } : all));
        }
      })
      .catch((e) => settle({ sending: false, error: String(e) }));
  };

  const receipt = lastSend?.receipt ?? null;
  // A closed inbox has its counts from the summary and no message.
  const inbox: ChatInbox | null = loaded ?? (summary ? { messages: [], evicted: summary.evicted } : null);

  const onDraftKey = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
      e.preventDefault();
      send();
    }
  };

  const canLink = linkDevice.trim() !== "" && linkSsh.trim() !== "" && !linking;

  const linkComputer = () => {
    if (!canLink) return;
    setLinking(true);
    setLinkError(null);
    setLinkResult(null);
    client.link(linkDevice, linkSsh, linkBinary.trim() || null)
      .then((value) => {
        if (!alive.current) return;
        setLinkResult({ kind: "linked", value });
        setLinkDevice("");
        setLinkSsh("");
        setLinkBinary("");
        refreshLive(true);
        refreshPeers(true);
      })
      .catch((e) => {
        if (alive.current) setLinkError(String(e));
      })
      .finally(() => {
        if (alive.current) setLinking(false);
      });
  };

  const unlink = (device: string) => {
    setUnlinking(null);
    setLinkError(null);
    setLinkResult(null);
    client.unlink(device)
      .then(() => {
        if (!alive.current) return;
        setLinkResult({ kind: "unlinked", device });
        refreshLive(true);
        refreshPeers(true);
      })
      .catch((e) => {
        if (alive.current) setLinkError(String(e));
      });
  };

  return {
    status,
    liveError: liveError ?? summaryError ?? inboxError,
    inbox,
    inboxCount: loaded?.total ?? summary?.unread ?? 0,
    inboxMore: loaded?.next != null,
    loadMoreInbox,
    receiptUpdate: receipt ? updates[receipt.msgId] ?? null : null,
    inboxOpen,
    setInboxOpen,
    peers,
    peersError,
    query,
    setQuery,
    list,
    visible,
    groups: groupByDevice(visible),
    selectedId,
    setSelectedId,
    chosen,
    draft,
    setDraft,
    canSend,
    sending,
    send,
    onDraftKey,
    receipt,
    sendError: lastSend?.error ?? null,
    linkDevice,
    setLinkDevice,
    linkSsh,
    setLinkSsh,
    linkBinary,
    setLinkBinary,
    canLink,
    linking,
    linkComputer,
    linkResult,
    linkError,
    unlinking,
    setUnlinking,
    unlink,
  };
}
