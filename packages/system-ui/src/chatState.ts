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
}

/** The receipt states that mean the chat has taken the message. */
const TOOK_IT = new Set(["delivered", "sent", "queued", "held"]);

export type ChatAgeUnit = "seconds" | "minutes" | "hours" | "days";

/** How long ago a moment was, in the largest whole unit that fits; never negative. */
export function chatAge(ms: number, now: number): { unit: ChatAgeUnit; count: number } {
  const secs = Math.max(0, Math.floor((now - ms) / 1000));
  if (secs < 60) return { unit: "seconds", count: secs };
  if (secs < 3600) return { unit: "minutes", count: Math.floor(secs / 60) };
  if (secs < 86400) return { unit: "hours", count: Math.floor(secs / 3600) };
  return { unit: "days", count: Math.floor(secs / 86400) };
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

/** The chat screen's state: the status, the chats and the inbox it reads, the selected chat and its draft, and linking. */
export function useChatState({ client, keptChatKey, keptDraftKey }: {
  client: ChatClient;
  keptChatKey: string;
  keptDraftKey: string;
}): ChatState {
  const [status, setStatus] = useState<ChatStatus | null>(null);
  const [liveError, setLiveError] = useState<string | null>(null);
  const [inbox, setInbox] = useState<ChatInbox | null>(null);
  const [inboxOpen, setInboxOpen] = useState(false);
  const [peers, setPeers] = useState<ChatPeer[] | null>(null);
  const [peersError, setPeersError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [selectedId, setSelectedId] = useState<string | null>(() => readKept(keptChatKey));
  const [draft, setDraft] = useState(() => readKept(keptDraftKey) ?? "");
  const [sends, setSends] = useState<Record<string, ChatSend>>({});
  const [linkDevice, setLinkDevice] = useState("");
  const [linkSsh, setLinkSsh] = useState("");
  const [linkBinary, setLinkBinary] = useState("");
  const [linking, setLinking] = useState(false);
  const [linkResult, setLinkResult] = useState<ChatLinkResult | null>(null);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [unlinking, setUnlinking] = useState<string | null>(null);

  const alive = useRef(false);
  const peersBusy = useRef(false);
  const selectedNow = useRef(selectedId);
  useEffect(() => {
    selectedNow.current = selectedId;
  }, [selectedId]);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const refreshLive = useCallback(() => {
    client.status()
      .then((value) => {
        if (!alive.current) return;
        setStatus(value);
        setLiveError(null);
      })
      .catch((e) => {
        if (alive.current) setLiveError(String(e));
      });
    client.inbox()
      .then((value) => {
        if (alive.current) setInbox(value);
      })
      .catch((e) => {
        if (alive.current) setLiveError(String(e));
      });
  }, [client]);

  const refreshPeers = useCallback(() => {
    if (peersBusy.current) return;
    peersBusy.current = true;
    client.peers()
      .then((list) => {
        if (!alive.current) return;
        setPeers(list);
        setPeersError(null);
      })
      .catch((e) => {
        if (alive.current) setPeersError(String(e));
      })
      .finally(() => {
        peersBusy.current = false;
      });
  }, [client]);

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

  const list = peers ?? [];
  const visible = filterChats(list, query);
  useEffect(() => writeKept(keptChatKey, selectedId), [keptChatKey, selectedId]);
  useEffect(() => writeKept(keptDraftKey, draft), [keptDraftKey, draft]);
  const chosen = list.find((p) => p.id === selectedId) ?? null;
  const lastSend = selectedId ? sends[selectedId] : undefined;
  const sending = lastSend?.sending ?? false;
  const canSend = chosen !== null && draft.trim() !== "" && !sending;

  const send = () => {
    if (!chosen || !canSend) return;
    const to = chosen.id;
    const text = draft;
    const settle = (result: ChatSend) => {
      if (alive.current) setSends((current) => ({ ...current, [to]: result }));
    };
    settle({ sending: true });
    client.send(to, text)
      .then((value) => {
        settle({ sending: false, receipt: value });
        // With another chat chosen, the same words may be meant for that one.
        if (alive.current && selectedNow.current === to && TOOK_IT.has(value.state)) {
          setDraft((current) => (current === text ? "" : current));
        }
      })
      .catch((e) => settle({ sending: false, error: String(e) }));
  };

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
        refreshLive();
        refreshPeers();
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
        refreshLive();
        refreshPeers();
      })
      .catch((e) => {
        if (alive.current) setLinkError(String(e));
      });
  };

  return {
    status,
    liveError,
    inbox,
    inboxCount: inbox?.messages.length ?? 0,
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
    receipt: lastSend?.receipt ?? null,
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
