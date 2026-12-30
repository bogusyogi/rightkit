/**
 * Agent access as the vault engine serves it (`vault.agent.*`, owner window only): the typed client, its shapes and the
 * mapping from what the engine sends. No call here carries or returns a secret; the engine alone decides what an approval
 * allows.
 */
import type { EngineCall } from "./engine.js";

/** The commands this client sends. */
export type AgentCommand =
  | "vault.agent.approvals"
  | "vault.agent.decide"
  | "vault.agent.grants"
  | "vault.agent.halt"
  | "vault.agent.pair"
  | "vault.agent.principals"
  | "vault.agent.receipts"
  | "vault.agent.resume"
  | "vault.agent.revoke";

export interface AgentPrincipalRef { id: string; display_name: string; harness: string }
export interface AgentPlan { connector: string; action: string; host: string; method: string; path: string }

/** The exact request of a one-time approval, as the engine shows it. `complete` is false when some of it was cut. */
export interface AgentOnceRequest {
  query: string;
  body: string;
  complete: boolean;
}

/** Checked facts from the engine, shown apart from what the agent claims (`stated`). */
export interface ApprovalCheckedFacts {
  agent?: string | null;
  prompt?: readonly string[];
  item?: string | null;
  field?: string | null;
  use?: string;
  tier?: number;
  host?: string;
  methods?: readonly string[];
  paths?: readonly string[];
  command?: string | null;
  command_directory?: string | null;
  command_variable?: string | null;
  command_sha256?: string | null;
  auth_header?: string | null;
  auth_prefix?: string | null;
  fill_target?: string | null;
  permissions?: Readonly<Record<string, string>> | null;
  repositories?: readonly string[] | null;
  idle_seconds?: number | null;
  duration_seconds?: number | null;
  uses?: number;
}

/** What the agent itself claimed; the engine does not verify these fields. */
export interface ApprovalStatedClaims {
  reason: string;
  claimed_target?: string | null;
}

export interface ApprovalRequest {
  request_id: string;
  /** Binds an approval to exactly this plan: the engine refuses an approve without it. */
  plan_hash: string;
  /** Six-digit matching code tying the prompt to the request the agent shows. */
  code?: string;
  /** Facts checked by the engine, kept apart from `stated`. */
  checked?: ApprovalCheckedFacts;
  /** Unverified claims supplied by the agent. */
  stated?: ApprovalStatedClaims;
  /** True when the plan is one exact call (no path template). */
  exact: boolean;
  principal: AgentPrincipalRef;
  /** The alias the agent asked to use. */
  service: string;
  /** `connector_call` for a service call, `ssh_sign` for an SSH signature. */
  operation: string;
  /** The target the agent claims. The engine does not check it. */
  target?: string;
  plan?: AgentPlan;
  /** Present when the request is a one-time request with an exact query and body. */
  once?: AgentOnceRequest;
  /** The reason the agent gives. The engine does not check it. */
  reason: string;
  task_id: string;
  duration_seconds?: number;
  /** Unix seconds. */
  requested_at: number;
  expires_at: number;
}

export interface AgentPeer { executable: string; user: string | null }

export interface AgentGrant {
  principal_id?: string;
  display_name?: string | null;
  service: string;
  host: string;
  methods: string[];
  paths: string[];
  uses_left: number;
  /** Unix seconds. */
  expires_at: number;
  last_used_at?: number | null;
  active: boolean;
}

export interface AgentPrincipal {
  id: string;
  display_name: string;
  harness: string;
  status: string;
  services: string[];
  item_ids: string[];
  paired_at: number;
  peer: AgentPeer;
  connected: boolean;
  ssh_key_count: number;
  grants: AgentGrant[];
}

/** A paired agent can be revoked unless it already is. */
export const canRevokeAgent = (principal: { status: string }): boolean => principal.status !== "revoked";

export interface AgentReceipt {
  receipt_id: string;
  request_id: string;
  task_id: string;
  principal_id: string;
  service: string;
  connector: string;
  action: string;
  target: string;
  method: string;
  path: string;
  decision: string;
  status: string;
  http_status?: number;
  at: number;
}

export type Decision = "approve" | "deny";
export interface DecideInput {
  request_id: string;
  plan_hash: string;
  decision: Decision;
  duration_seconds?: number;
  uses?: number;
  /** For pinned-command (`run`) grants only; off by default unless explicitly enabled by the owner. */
  allow_output?: boolean;
}

export interface PairInput {
  display_name: string;
  /** Optional. Left out when empty. */
  harness?: string;
  /** Full path of the program that will ask for credentials. Required by the engine. */
  executable: string;
  /** The OS user the program runs as. Required by the engine. */
  user: string;
}

export interface AgentKillSwitch { halted: boolean; stored: boolean }

/** One pending request as the engine sends it (`vault.agent.approvals`). */
interface RawApproval {
  request_id: string; plan_hash: string; code?: string | null; checked?: ApprovalCheckedFacts | null;
  stated?: ApprovalStatedClaims | null;
  principal_id: string; display_name?: string | null; harness?: string | null;
  service: string; operation: string; connector: string; action: string; host: string; method: string; path: string;
  exact: boolean; claimed_target?: string | null; reason: string; task_id: string;
  requested_duration_seconds?: number | null; created_at: number; expires_at: number;
  once?: { query: string; body: string; complete: boolean } | null;
}

interface RawGrant {
  principal_id?: string; display_name?: string | null; service: string; host: string;
  methods: string[]; paths: string[]; uses_left: number; expires_at: number; last_used_at?: number | null; active: boolean;
}

interface RawPrincipal {
  id: string; display_name: string; harness: string; status: string; paired_at: number;
  peer: { executable: string; user: string | null };
  connected: boolean;
  aliases: { alias: string; item_id: string }[]; ssh_keys: string[];
  grants: RawGrant[];
}

const toApproval = (r: RawApproval): ApprovalRequest => ({
  request_id: r.request_id,
  plan_hash: r.plan_hash,
  ...(r.code ? { code: r.code } : {}),
  ...(r.checked ? { checked: r.checked } : {}),
  ...(r.stated ? { stated: r.stated } : {}),
  exact: r.exact,
  principal: { id: r.principal_id, display_name: r.display_name ?? r.principal_id, harness: r.harness ?? "" },
  service: r.service,
  operation: r.operation,
  target: r.claimed_target ?? undefined,
  plan: { connector: r.connector, action: r.action, host: r.host, method: r.method, path: r.path },
  ...(r.once ? { once: { query: r.once.query, body: r.once.body, complete: r.once.complete } } : {}),
  reason: r.reason,
  task_id: r.task_id,
  duration_seconds: r.requested_duration_seconds ?? undefined,
  requested_at: r.created_at,
  expires_at: r.expires_at,
});

const toGrant = (g: RawGrant): AgentGrant => ({
  principal_id: g.principal_id,
  display_name: g.display_name ?? null,
  service: g.service,
  host: g.host,
  methods: g.methods,
  paths: g.paths,
  uses_left: g.uses_left,
  expires_at: g.expires_at,
  last_used_at: g.last_used_at ?? null,
  active: g.active,
});

const toPrincipal = (p: RawPrincipal): AgentPrincipal => ({
  id: p.id,
  display_name: p.display_name,
  harness: p.harness,
  status: p.status,
  paired_at: p.paired_at,
  services: p.aliases.map((a) => a.alias),
  item_ids: [...p.aliases.map((a) => a.item_id), ...p.ssh_keys],
  peer: { executable: p.peer.executable, user: p.peer.user },
  connected: p.connected,
  ssh_key_count: p.ssh_keys.length,
  grants: p.grants.map((g) => toGrant({ ...g, principal_id: p.id, display_name: p.display_name })),
});

/** The agents that may use an item: paired and active, with the item among theirs. */
export const agentsForItem = <T extends Pick<AgentPrincipal, "status" | "item_ids">>(principals: readonly T[], itemId: string): T[] =>
  principals.filter((p) => p.status === "active" && p.item_ids.includes(itemId));

/** The typed calls over an injected engine call. */
export function createAgentClient(call: EngineCall<AgentCommand>) {
  return {
    approvals: async () => (await call<{ approvals: RawApproval[] }>("vault.agent.approvals")).approvals.map(toApproval),
    decide: (input: DecideInput) => call<{ status: string }>("vault.agent.decide", { ...input }),
    principals: async () => (await call<{ principals: RawPrincipal[] }>("vault.agent.principals")).principals.map(toPrincipal),
    pair: (input: PairInput) => call<{ principal_id: string; status: string }>("vault.agent.pair", {
      display_name: input.display_name,
      ...(input.harness ? { harness: input.harness } : {}),
      peer: { executable: input.executable, user: input.user },
    }),
    revoke: (principalId: string) => call<{ status: string }>("vault.agent.revoke", { principal_id: principalId }),
    receipts: async (principalId?: string, limit = 50) => (await call<{ receipts: AgentReceipt[] }>("vault.agent.receipts", principalId ? { principal_id: principalId, limit } : { limit })).receipts,
    /** Every grant the vault holds, and whether agent access is stopped. */
    grants: async () => {
      const raw = await call<{ grants: RawGrant[]; halted: boolean }>("vault.agent.grants");
      return { grants: raw.grants.map(toGrant), halted: raw.halted };
    },
    /** The owner's global stop: every agent method is refused until resumed. */
    halt: () => call<AgentKillSwitch>("vault.agent.halt"),
    resume: () => call<AgentKillSwitch>("vault.agent.resume"),
  };
}
export type AgentClient = ReturnType<typeof createAgentClient>;
