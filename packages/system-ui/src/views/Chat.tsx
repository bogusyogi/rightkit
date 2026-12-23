// Chats on this computer and the linked ones: pick one and send it a message, read unread replies, link and unlink
// computers over SSH. The host owns the commands, words, classes, icons and the keys the chat and draft are kept under.
import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Button, ConfirmDialog, Input, Textarea } from "@rightkit/react-shell/react";
import { readKept, writeKept } from "@rightkit/react-shell";
import { clearVisibleInterval, visibleInterval } from "../visible.js";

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

export interface ChatLabels {
  ageDays: (n: number) => string;
  ageHours: (n: number) => string;
  ageMinutes: (n: number) => string;
  ageSeconds: (n: number) => string;
  chatOff: string;
  chatsOn: (count: number, device: string) => string;
  chatsTitle: string;
  chooseChat: string;
  computerName: string;
  computerPlaceholder: string;
  draftPlaceholder: string;
  evicted: (count: number) => string;
  hubNotRunning: string;
  inbox: string;
  inboxIntro: string;
  intro: string;
  justNow: string;
  lastReachedAgo: (age: string) => string;
  lastSeenAgo: (age: string) => string;
  link: string;
  linkHeading: string;
  linkIntro: string;
  linkOffline: (device: string, since: string) => string;
  linkReached: (device: string, age: string) => string;
  linked: (device: string, ssh: string, count: number) => string;
  linkedAria: string;
  linking: string;
  messageMeta: (from: string, chat: string, seen: string) => string;
  messageText: string;
  messageTitle: string;
  messageTo: (display: string) => string;
  neverReached: string;
  noChats: string;
  noLinked: string;
  noLongerListed: string;
  noMatch: string;
  noUnread: string;
  notSeen: string;
  remotePath: string;
  remotePlaceholder: string;
  reading: string;
  readingChats: string;
  receiptDelivered: string;
  receiptHeld: string;
  receiptQueued: string;
  receiptRefused: string;
  receiptSent: string;
  receiptUnknown: string;
  receiptUnsupported: string;
  searchAria: string;
  searchPlaceholder: string;
  send: string;
  sendHint: string;
  sending: string;
  sshHost: string;
  sshPlaceholder: string;
  statusAria: string;
  unlink: string;
  unlinkDescription: string;
  unlinkTitle: (device: string) => string;
  unlinked: (device: string) => string;
}

export interface ChatClassNames {
  page?: string;
  intro?: string;
  panel?: string;
  status?: string;
  linkLine?: string;
  linkError?: string;
  main?: string;
  chats?: string;
  search?: string;
  sub?: string;
  device?: string;
  list?: string;
  item?: string;
  name?: string;
  meta?: string;
  compose?: string;
  field?: string;
  composeFoot?: string;
  receipt?: string;
  disclosure?: string;
  inbox?: string;
  message?: string;
  linkRow?: string;
  linkName?: string;
  form?: string;
  error?: string;
  kind?: (kind: string) => string;
}

export interface ChatViewProps {
  client: ChatClient;
  labels: ChatLabels;
  classNames?: ChatClassNames;
  icons: { search: ReactNode; open: ReactNode; closed: ReactNode };
  kindName: (kind: string) => string;
  keptChatKey: string;
  keptDraftKey: string;
}

const TOOK_IT = new Set(["delivered", "sent", "queued", "held"]);

function receiptWord(t: ChatLabels, state: string): string {
  switch (state) {
    case "delivered":
      return t.receiptDelivered;
    case "sent":
      return t.receiptSent;
    case "queued":
      return t.receiptQueued;
    case "held":
      return t.receiptHeld;
    case "refused":
      return t.receiptRefused;
    case "unsupported":
      return t.receiptUnsupported;
    case "unknown":
      return t.receiptUnknown;
    default:
      return state;
  }
}

function ageOf(t: ChatLabels, ms: number): string {
  const secs = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (secs < 60) return t.ageSeconds(secs);
  if (secs < 3600) return t.ageMinutes(Math.floor(secs / 60));
  if (secs < 86400) return t.ageHours(Math.floor(secs / 3600));
  return t.ageDays(Math.floor(secs / 86400));
}

function lastSeen(t: ChatLabels, ms: number | null): string {
  return ms ? t.lastSeenAgo(ageOf(t, ms)) : t.notSeen;
}

function linkLine(t: ChatLabels, link: ChatLink): string {
  if (link.online) return t.linkReached(link.device, link.lastOkMs ? ageOf(t, link.lastOkMs) : t.justNow);
  const since = link.lastOkMs ? t.lastReachedAgo(ageOf(t, link.lastOkMs)) : t.neverReached;
  return t.linkOffline(link.device, since);
}

function groupByDevice(chats: ChatPeer[]): [string, ChatPeer[]][] {
  const groups = new Map<string, ChatPeer[]>();
  for (const chat of chats) {
    const rows = groups.get(chat.device) ?? [];
    rows.push(chat);
    groups.set(chat.device, rows);
  }
  const isLocal = (rows: ChatPeer[]) => (rows.some((p) => p.local) ? 1 : 0);
  return Array.from(groups.entries()).sort(([, a], [, b]) => isLocal(b) - isLocal(a));
}

/** What became of the last message to one chat. */
interface ChatSend {
  sending: boolean;
  receipt?: ChatReceipt;
  error?: string;
}

export function ChatView({ client, labels: t, classNames: c = {}, icons, kindName, keptChatKey, keptDraftKey }: ChatViewProps) {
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
  const [linkNote, setLinkNote] = useState<string | null>(null);
  const [linkError, setLinkError] = useState<string | null>(null);
  const [unlinking, setUnlinking] = useState<string | null>(null);

  const inboxBodyId = useId();
  const alive = useRef(false);
  const peersBusy = useRef(false);
  const selectedNow = useRef(selectedId);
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
  const q = query.trim().toLowerCase();
  const visible = q
    ? list.filter((p) => [p.name, p.account, p.device, p.kind, p.folder, p.state].join(" ").toLowerCase().includes(q))
    : list;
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
    setLinkNote(null);
    client.link(linkDevice, linkSsh, linkBinary.trim() || null)
      .then((value) => {
        if (!alive.current) return;
        setLinkNote(t.linked(value.device, value.ssh, value.chats));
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
    setLinkNote(null);
    client.unlink(device)
      .then(() => {
        if (!alive.current) return;
        setLinkNote(t.unlinked(device));
        refreshLive();
        refreshPeers();
      })
      .catch((e) => {
        if (alive.current) setLinkError(String(e));
      });
  };

  let statusLine = t.reading;
  if (status && !status.enabled) {
    statusLine = t.chatOff;
  } else if (status) {
    statusLine = t.chatsOn(status.chatsHere, status.device);
    if (!status.hubRunning) {
      statusLine += ` ${t.hubNotRunning}`;
    }
  }

  const groups = groupByDevice(visible);
  const inboxCount = inbox?.messages.length ?? 0;

  return (
    <div className={c.page}>
      <p className={c.intro}>
        {t.intro}
      </p>

      <section className={c.panel} aria-label={t.statusAria}>
        <div className={c.status} role="status">{statusLine}</div>
        {liveError && <div className={c.error} role="alert">{liveError}</div>}
        {status?.enabled && status.links.map((link) => (
          <div key={link.device} className={c.linkLine}>
            <span>{linkLine(t, link)}</span>
            {!link.online && link.lastError && <span className={c.linkError}>{link.lastError}</span>}
          </div>
        ))}
      </section>

      <div className={c.main}>
        <section className={c.chats} aria-label={t.chatsTitle}>
          <h2>{t.chatsTitle}</h2>
          <label className={c.search}>
            {icons.search}
            <Input
              type="search"
              aria-label={t.searchAria}
              placeholder={t.searchPlaceholder}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </label>
          {peersError && <div className={c.error} role="alert">{peersError}</div>}
          {peers === null && !peersError && <p className={c.sub}>{t.readingChats}</p>}
          {peers !== null && list.length === 0 && (
            <p className={c.sub}>{t.noChats}</p>
          )}
          {peers !== null && list.length > 0 && visible.length === 0 && <p className={c.sub}>{t.noMatch}</p>}
          {groups.map(([device, rows]) => (
            <div key={device} className={c.device}>
              <h3>{device}</h3>
              <ul className={c.list}>
                {rows.map((p) => (
                  <li key={p.id}>
                    <Button variant="ghost"
                      className={c.item}
                      aria-pressed={p.id === selectedId}
                      onClick={() => {
                        selectedNow.current = p.id;
                        setSelectedId(p.id);
                      }}
                    >
                      <span className={c.kind?.(p.kind)}>{kindName(p.kind)}</span>
                      <span className={c.name} title={p.folder || undefined}>{p.name}</span>
                      <span className={c.meta}>
                        {p.account ? `${p.account} · ` : ""}{p.state}
                        {p.liveness !== "unknown" ? ` · ${p.liveness}` : ""} · {lastSeen(t, p.updatedMs)}
                      </span>
                    </Button>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </section>

        <section className={c.compose} aria-label={t.messageTitle}>
          <h2>{chosen ? t.messageTo(chosen.display) : t.messageTitle}</h2>
          {!chosen && <p className={c.sub}>{selectedId ? t.noLongerListed : t.chooseChat}</p>}
          <label className={c.field}>
            <span>{t.messageText}</span>
            <Textarea
              unstyled
              rows={5}
              value={draft}
              disabled={!chosen}
              placeholder={t.draftPlaceholder}
              onChange={(e) => setDraft(e.target.value)}
              onKeyDown={onDraftKey}
            />
          </label>
          <div className={c.composeFoot}>
            <span className={c.sub}>{t.sendHint}</span>
            <Button variant="primary" size="sm" disabled={!canSend} onClick={send}>
              {sending ? t.sending : t.send}
            </Button>
          </div>
          {lastSend?.error && <div className={c.error} role="alert">{lastSend.error}</div>}
          {lastSend?.receipt && (
            <div className={c.receipt} role="status">
              <strong>{lastSend.receipt.chat}:</strong> {receiptWord(t, lastSend.receipt.state)} {lastSend.receipt.detail}
            </div>
          )}
        </section>
      </div>

      <section className={c.panel} aria-label={t.inbox}>
        <Button variant="ghost"
          className={c.disclosure}
          aria-expanded={inboxOpen}
          aria-controls={inboxBodyId}
          onClick={() => setInboxOpen((open) => !open)}
        >
          {inboxOpen ? icons.open : icons.closed}
          {t.inbox}{inbox ? ` (${inboxCount})` : ""}
        </Button>
        {inboxOpen && (
          <div id={inboxBodyId} className={c.inbox}>
            <p className={c.sub}>
              {t.inboxIntro}
            </p>
            {inboxCount === 0 && <p className={c.sub}>{t.noUnread}</p>}
            {inbox?.messages.map((m) => (
              <div key={m.id} className={c.message}>
                <div className={c.sub}>
                  {t.messageMeta(m.from, m.chat, lastSeen(t, m.receivedMs))}
                </div>
                <pre>{m.body}</pre>
              </div>
            ))}
            {inbox && inbox.evicted > 0 && (
              <p className={c.sub}>{t.evicted(inbox.evicted)}</p>
            )}
          </div>
        )}
      </section>

      <section className={c.panel} aria-label={t.linkedAria}>
        <h2>{t.linkHeading}</h2>
        <p className={c.sub}>
          {t.linkIntro}
        </p>
        {status?.links.map((link) => (
          <div key={link.device} className={c.linkRow}>
            <span className={c.linkName}>{link.device} <span className={c.sub}>{link.ssh}</span></span>
            <Button size="sm" variant="secondary" onClick={() => setUnlinking(link.device)}>
              {t.unlink}
            </Button>
          </div>
        ))}
        {status && status.links.length === 0 && <p className={c.sub}>{t.noLinked}</p>}
        <div className={c.form}>
          <label className={c.field}>
            <span>{t.computerName}</span>
            <Input type="text" value={linkDevice} placeholder={t.computerPlaceholder} onChange={(e) => setLinkDevice(e.target.value)} />
          </label>
          <label className={c.field}>
            <span>{t.sshHost}</span>
            <Input type="text" value={linkSsh} placeholder={t.sshPlaceholder} onChange={(e) => setLinkSsh(e.target.value)} />
          </label>
          <label className={c.field}>
            <span>{t.remotePath}</span>
            <Input type="text" value={linkBinary} placeholder={t.remotePlaceholder} onChange={(e) => setLinkBinary(e.target.value)} />
          </label>
          <Button size="sm" variant="primary" disabled={!canLink} onClick={linkComputer}>
            {linking ? t.linking : t.link}
          </Button>
        </div>
        {linkNote && <div className={c.sub} role="status">{linkNote}</div>}
        {linkError && <div className={c.error} role="alert">{linkError}</div>}
      </section>

      {unlinking && (
        <ConfirmDialog
          danger
          title={t.unlinkTitle(unlinking)}
          description={t.unlinkDescription}
          confirmLabel={t.unlink}
          onConfirm={() => unlink(unlinking)}
          onCancel={() => setUnlinking(null)}
        />
      )}
    </div>
  );
}
