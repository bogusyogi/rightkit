// The `@` calls of the chat composer: what can be called, the typed chip a choice makes, what Send does with it and
// the card the result returns to. Nothing here reads message text to decide on a call: only a chip does.
import { useCallback, useRef, useState } from "react";

export type CallableTarget =
  | { kind: "existing_session"; device: string; session_id: string; generation: number | string }
  | { kind: "new_model_chat"; provider: string; profile: string; model: string }
  | { kind: "registered_agent"; agent_id: string; revision: number | string };

/** A target as sent. `reference` names one without calling it. */
export type ChatCallTarget = CallableTarget | { kind: "reference"; target: CallableTarget };

export interface CallSessionOption {
  device: string;
  session_id: string;
  generation: number | string;
  title: string;
  provider: string;
  account: string;
  /** Empty when not known. */
  project: string;
  updatedMs: number | null;
  /** Why it cannot be called (revoked, unsupported, gone); null or absent when it can. */
  unavailable?: string | null;
}

export interface CallModelOption {
  provider: string;
  profile: string;
  model: string;
  label: string;
  account: string;
  unavailable?: string | null;
}

export interface CallAgentOption {
  agent_id: string;
  revision: number | string;
  name: string;
  unavailable?: string | null;
}

export interface ChatCallCatalog {
  sessions: CallSessionOption[];
  models: CallModelOption[];
  agents: CallAgentOption[];
}

export type CallGroup = "chats" | "models" | "agents";
/** What Send would do, shown before it. */
export type CallAction = "continue" | "start" | "run";

export interface CallOption {
  key: string;
  group: CallGroup;
  action: CallAction;
  target: CallableTarget;
  title: string;
  /** Provider, account, device and project where known. */
  details: string[];
  unavailable: string | null;
}

/** The typed chip in the composer. Only a choice in the picker makes one; it is never read from text. */
export interface CallChip extends CallOption {
  reference: boolean;
}

function targetKey(t: CallableTarget): string {
  switch (t.kind) {
    case "existing_session":
      return JSON.stringify([t.kind, t.device, t.session_id]);
    case "new_model_chat":
      return JSON.stringify([t.kind, t.provider, t.profile, t.model]);
    case "registered_agent":
      return JSON.stringify([t.kind, t.agent_id]);
  }
}

function option(group: CallGroup, action: CallAction, target: CallableTarget, title: string, details: string[], unavailable: string | null | undefined): CallOption {
  return { key: targetKey(target), group, action, target, title, details: details.filter((d) => d !== ""), unavailable: unavailable ?? null };
}

/** The picker's groups in their order, recent chats first, narrowed by a search. Empty groups are left out. */
export function callGroups(catalog: ChatCallCatalog, query: string): { group: CallGroup; options: CallOption[] }[] {
  const chats = [...catalog.sessions]
    .sort((a, b) => (b.updatedMs ?? 0) - (a.updatedMs ?? 0))
    .map((s) => option("chats", "continue", { kind: "existing_session", device: s.device, session_id: s.session_id, generation: s.generation }, s.title, [s.provider, s.account, s.device, s.project], s.unavailable));
  // Chats that would read the same also show the start of their session id.
  const reads = (o: CallOption) => JSON.stringify([o.title, ...o.details]);
  const seen = new Map<string, number>();
  for (const chat of chats) seen.set(reads(chat), (seen.get(reads(chat)) ?? 0) + 1);
  const twins = new Set(chats.filter((c) => (seen.get(reads(c)) ?? 0) > 1));
  for (const chat of twins) {
    if (chat.target.kind === "existing_session") chat.details = [...chat.details, chat.target.session_id.slice(0, 8)];
  }
  const groups: { group: CallGroup; options: CallOption[] }[] = [
    { group: "chats", options: chats },
    { group: "models", options: catalog.models.map((m) => option("models", "start", { kind: "new_model_chat", provider: m.provider, profile: m.profile, model: m.model }, m.label, [m.provider, m.account, m.profile], m.unavailable)) },
    { group: "agents", options: catalog.agents.map((a) => option("agents", "run", { kind: "registered_agent", agent_id: a.agent_id, revision: a.revision }, a.name, [], a.unavailable)) },
  ];
  const q = query.trim().toLowerCase();
  return groups
    .map(({ group, options }) => ({ group, options: options.filter((o) => !q || [o.title, ...o.details].join(" ").toLowerCase().includes(q)) }))
    .filter((g) => g.options.length > 0);
}

export type CallRefusal = "gone" | "changed" | "unavailable" | "empty";

export type SendPlan =
  /** A plain message through the chat's usual send. */
  | { kind: "message"; text: string; references: ChatCallTarget[] }
  | { kind: "call"; target: CallableTarget; brief: string }
  | { kind: "refused"; reason: CallRefusal };

/**
 * What the user's Send does. Without a chip, or with a reference-only one, it is a plain message whatever the text
 * holds. A chip whose target is gone or changed is refused, never replaced by another one.
 */
export function planSend(text: string, chip: CallChip | null, catalog: ChatCallCatalog): SendPlan {
  if (!chip) return { kind: "message", text, references: [] };
  if (chip.reference) return { kind: "message", text, references: [{ kind: "reference", target: chip.target }] };
  const now = callGroups(catalog, "").flatMap((g) => g.options).find((o) => o.key === chip.key);
  if (!now) return { kind: "refused", reason: "gone" };
  if (now.unavailable !== null) return { kind: "refused", reason: "unavailable" };
  if (JSON.stringify(now.target) !== JSON.stringify(chip.target)) return { kind: "refused", reason: "changed" };
  if (text.trim() === "") return { kind: "refused", reason: "empty" };
  return { kind: "call", target: chip.target, brief: text };
}

export type CallState = "sending" | "queued" | "picked_up" | "replied" | "refused" | "expired" | "unknown";

/** The card a call's result returns to, naming who was asked. */
export interface CallCard {
  callId: string;
  action: CallAction;
  target: CallableTarget;
  title: string;
  details: string[];
  state: CallState;
  /** The reply, or why it was refused. */
  body: string | null;
}

export interface CallUpdate {
  callId: string;
  state: Exclude<CallState, "sending">;
  body?: string | null;
}

const RANK: Record<CallState, number> = { sending: 0, unknown: 1, queued: 2, picked_up: 3, expired: 4, refused: 5, replied: 5 };

/** The card after a later word: only for its own call, never backwards, and a reply or refusal stays. */
export function applyCallUpdate(card: CallCard, update: CallUpdate): CallCard {
  if (update.callId !== card.callId || RANK[update.state] <= RANK[card.state]) return card;
  return { ...card, state: update.state, body: update.body ?? card.body };
}

export interface CallRequest {
  callId: string;
  target: CallableTarget;
  brief: string;
}

export interface ChatCallClient {
  /** Read only when the picker is opened. */
  catalog(): Promise<ChatCallCatalog>;
  call(request: CallRequest): Promise<CallUpdate>;
}

export type SubmitOutcome =
  | Extract<SendPlan, { kind: "message" | "refused" }>
  /** The call is under way or answered; the chip is cleared and the host drops the draft. */
  | { kind: "called"; callId: string }
  /** The call was answered `refused` or `expired`: the words were not taken. The chip stays and the card says why. */
  | { kind: "not_taken"; callId: string; state: "refused" | "expired" }
  /** The call's fate is not known; sending the same again reuses its id. */
  | { kind: "unknown"; callId: string }
  | { kind: "busy" };

const NOTHING: ChatCallCatalog = { sessions: [], models: [], agents: [] };

/**
 * The composer's call state. `submit` is for the user's explicit Send only; the host sends a `message` outcome
 * through its usual send, and keeps the draft unless the outcome is `message` or `called`. After `not_taken` the
 * same Send is a new call, with a new id; after `unknown` it reuses the id.
 */
export function useChatCalls({ client }: { client: ChatCallClient }) {
  const [open, setOpen] = useState(false);
  const [catalog, setCatalog] = useState<ChatCallCatalog | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [chip, setChip] = useState<CallChip | null>(null);
  const [cards, setCards] = useState<CallCard[]>([]);
  const reading = useRef(0);
  const busy = useRef(false);
  const unsettled = useRef<{ intent: string; callId: string } | null>(null);

  const openPicker = useCallback(() => {
    const mine = ++reading.current;
    setOpen(true);
    setLoadError(null);
    client.catalog()
      .then((value) => {
        if (mine === reading.current) setCatalog(value);
      })
      .catch((e) => {
        if (mine === reading.current) setLoadError(String(e));
      });
  }, [client]);

  const close = useCallback(() => setOpen(false), []);

  const choose = useCallback((chosen: CallOption, reference: boolean) => {
    if (chosen.unavailable !== null) return;
    setChip({ ...chosen, reference });
    setOpen(false);
  }, []);

  const removeChip = useCallback(() => setChip(null), []);

  const update = useCallback((later: CallUpdate) => setCards((all) => all.map((card) => applyCallUpdate(card, later))), []);

  const submit = async (text: string): Promise<SubmitOutcome> => {
    if (busy.current) return { kind: "busy" };
    const plan = planSend(text, chip, catalog ?? NOTHING);
    if (plan.kind === "message") setChip(null);
    if (plan.kind !== "call" || !chip) return plan as Exclude<SendPlan, { kind: "call" }>;
    const intent = JSON.stringify([plan.target, plan.brief]);
    const callId = unsettled.current?.intent === intent ? unsettled.current.callId : crypto.randomUUID();
    const card: CallCard = { callId, action: chip.action, target: plan.target, title: chip.title, details: chip.details, state: "sending", body: null };
    busy.current = true;
    setCards((all) => (all.some((c) => c.callId === callId) ? all : [...all, card]));
    try {
      const first = await client.call({ callId, target: plan.target, brief: plan.brief });
      update(first);
      if (first.state !== "unknown") {
        unsettled.current = null;
        if (first.state === "refused" || first.state === "expired") return { kind: "not_taken", callId, state: first.state };
        setChip(null);
        return { kind: "called", callId };
      }
    } catch {
      update({ callId, state: "unknown" });
    } finally {
      busy.current = false;
    }
    unsettled.current = { intent, callId };
    return { kind: "unknown", callId };
  };

  return { open, openPicker, close, catalog, loadError, chip, choose, removeChip, submit, cards, update };
}
