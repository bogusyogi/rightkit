/**
 * Workload enrollment and revocation as the vault engine serves them (`vault.workload.*`): the typed client, the enrollment
 * step machine, the form draft rules and the limits on a grant. Nothing here carries a key or a secret: the engine reads
 * the shared credentials and seals each one to the machine's own key. The messages between the window and the machine's
 * enroll command are public data.
 */
import type { EngineCall } from "./engine.js";
import type { EnrollState } from "./enrollController.js";
import { classifyPairingError, type PairingFailure } from "./pairing.js";
import type { SyncSeverity } from "./sync.js";
import type { ItemSummary } from "./vault.js";

/** A message carried between the machine and the window, kept as the JSON it is: the engine reads it. */
export type WireMessage = Record<string, unknown>;

export type WorkloadCommand =
  | "vault.workload.catalog"
  | "vault.workload.list"
  | "vault.workload.begin"
  | "vault.workload.reveal"
  | "vault.workload.issue"
  | "vault.workload.revoke"
  | "vault.workload.revocations";

export interface Workload {
  id: string;
  label: string;
  /** The machine's device id. */
  workload: string;
  status: "active" | "expired" | "revoked";
  /** Unix seconds. */
  issued_at: number;
  expires_at: number;
  revoked_at?: number | null;
  agents: string[];
  services: number;
}

export type WorkloadStatus = Workload["status"];

export interface ConnectorInfo {
  id: string;
  actions: string[];
}

/** Severity of an enrolled workload: a revoked one is `bad`, an active one `ok`, an expired one `idle`. */
export const workloadSeverity = (status: WorkloadStatus): SyncSeverity =>
  status === "active" ? "ok" : status === "revoked" ? "bad" : "idle";

/** Whether a workload can still be revoked. An expired one can. */
export const canRevokeWorkload = (workload: Pick<Workload, "status">): boolean => workload.status !== "revoked";

export interface AliasInput {
  alias: string;
  connector: string;
  item_id: string;
  secret_field: string;
}

export interface GrantInput {
  alias: string;
  operation: string;
  uses?: number;
}

export interface AgentInput {
  name: string;
  harness: string;
  /** The absolute path of the agent program on the machine. The machine's OS must identify it on every connection. */
  executable: string;
  user?: string;
  aliases: AliasInput[];
  grants: GrantInput[];
}

export interface IssueInput {
  session: string;
  /** The six digits the machine shows. Three wrong ones end the enrollment. */
  code: string;
  days: number;
  grace_minutes?: number;
  principals: AgentInput[];
}

/** The limits the engine enforces on an issue (`days` 1 to 90, `grace_minutes` 1 to 1440); the form checks the same. */
export const WORKLOAD_MAX_DAYS = 90;
export const WORKLOAD_MAX_GRACE_MINUTES = 1440;

/** One service of an agent as the form holds it. `uses` is text until it is read. */
export interface ServiceDraft {
  alias: string;
  connector: string;
  itemId: string;
  field: string;
  actions: string[];
  uses: string;
}

export interface AgentDraft {
  name: string;
  harness: string;
  executable: string;
  user: string;
  services: ServiceDraft[];
}

export const newServiceDraft = (connectors: readonly ConnectorInfo[]): ServiceDraft => ({
  alias: "",
  connector: connectors[0]?.id ?? "",
  itemId: "",
  field: "",
  actions: [],
  uses: "100",
});

export const newAgentDraft = (connectors: readonly ConnectorInfo[]): AgentDraft => ({
  name: "",
  harness: "",
  executable: "",
  user: "",
  services: [newServiceDraft(connectors)],
});

/** The items a workload can be given: only API credentials. */
export const shareableItems = (items: readonly ItemSummary[]): ItemSummary[] => items.filter((i) => i.kind === "api_credential");

export type AgentDraftAction =
  | { type: "patch_agent"; agent: number; patch: Partial<Omit<AgentDraft, "services">> }
  | { type: "patch_service"; agent: number; service: number; patch: Partial<ServiceDraft> }
  | { type: "toggle_action"; agent: number; service: number; action: string; on: boolean }
  | { type: "add_agent" }
  | { type: "remove_agent"; agent: number }
  | { type: "add_service"; agent: number }
  | { type: "remove_service"; agent: number; service: number };

/** What a service can be given: the actions of its connector and the secret fields of its item. */
export const serviceOffers = (
  service: Pick<ServiceDraft, "connector" | "itemId">,
  connectors: readonly ConnectorInfo[],
  items: readonly Pick<ItemSummary, "id" | "secret_fields">[],
): { actions: readonly string[]; fields: readonly string[] } => ({
  actions: connectors.find((c) => c.id === service.connector)?.actions ?? [],
  fields: items.find((i) => i.id === service.itemId)?.secret_fields ?? [],
});

/** An enrollment keeps at least one agent, and each agent at least one service. */
export const canRemoveAgent = (agents: readonly AgentDraft[]): boolean => agents.length > 1;
export const canRemoveService = (agent: Pick<AgentDraft, "services">): boolean => agent.services.length > 1;

/**
 * One change to the drafts. Choosing a connector clears the ticked actions, and choosing an item clears the field: each
 * belongs to the choice it was made under. The last agent and an agent's last service are not removed.
 */
export function agentDraftReducer(agents: readonly AgentDraft[], action: AgentDraftAction, connectors: readonly ConnectorInfo[]): AgentDraft[] {
  if (action.type === "add_agent") return [...agents, newAgentDraft(connectors)];
  if (action.type === "remove_agent") return canRemoveAgent(agents) ? agents.filter((_, i) => i !== action.agent) : [...agents];
  const services = (list: readonly ServiceDraft[]): ServiceDraft[] => {
    if (action.type === "add_service") return [...list, newServiceDraft(connectors)];
    if (action.type === "remove_service") return canRemoveService({ services: [...list] }) ? list.filter((_, j) => j !== action.service) : [...list];
    if (action.type === "patch_agent") return [...list];
    return list.map((s, j) => {
      if (j !== action.service) return s;
      if (action.type === "toggle_action") {
        return { ...s, actions: action.on ? [...s.actions, action.action] : s.actions.filter((x) => x !== action.action) };
      }
      const { patch } = action;
      return { ...s, ...patch, ...("connector" in patch ? { actions: [] } : {}), ...("itemId" in patch ? { field: "" } : {}) };
    });
  };
  return agents.map((a, i) => {
    if (i !== action.agent) return a;
    if (action.type === "patch_agent") return { ...a, ...action.patch };
    return { ...a, services: services(a.services) };
  });
}

/** A service is ready when it has an alias, a connector, an item, a secret field, one action and a positive whole number of uses. */
export const serviceReady = (s: ServiceDraft): boolean =>
  s.alias.trim() !== "" &&
  s.connector !== "" &&
  s.itemId !== "" &&
  s.field !== "" &&
  s.actions.length > 0 &&
  Number.isInteger(Number(s.uses)) &&
  Number(s.uses) > 0;

export const agentReady = (a: AgentDraft): boolean =>
  a.name.trim() !== "" && a.executable.trim() !== "" && a.services.length > 0 && a.services.every(serviceReady);

/** What the engine takes: one alias per service and one standing grant per ticked action. */
export const toAgentInput = (a: AgentDraft): AgentInput => ({
  name: a.name.trim(),
  harness: a.harness.trim(),
  executable: a.executable.trim(),
  ...(a.user.trim() === "" ? {} : { user: a.user.trim() }),
  aliases: a.services.map((s) => ({ alias: s.alias.trim(), connector: s.connector, item_id: s.itemId, secret_field: s.field })),
  grants: a.services.flatMap((s) => s.actions.map((operation) => ({ alias: s.alias.trim(), operation, uses: Number(s.uses) }))),
});

/** Whether the issue step may be sent: six digits typed, every agent ready, and days and grace within the engine's limits. */
export function issueReady(typedCode: string, agents: readonly AgentDraft[], days: string, graceMinutes: string): boolean {
  const d = Number(days);
  const g = Number(graceMinutes);
  return (
    /^\d{6}$/.test(typedCode.trim()) &&
    agents.length > 0 &&
    agents.every(agentReady) &&
    Number.isInteger(d) && d >= 1 && d <= WORKLOAD_MAX_DAYS &&
    Number.isInteger(g) && g >= 1 && g <= WORKLOAD_MAX_GRACE_MINUTES
  );
}

export type EnrollStep = EnrollState["step"];
export type EnrollEvent = "started" | "begun" | "offer_shown" | "revealed" | "issued" | "reset";

/** The enrollment step after an event. `reset` returns to the list from any step. */
export function enrollNext(step: EnrollStep, event: EnrollEvent): EnrollStep | undefined {
  if (event === "reset") return "list";
  if (event === "started" && step === "list") return "request";
  if (event === "begun" && step === "request") return "offer";
  if (event === "offer_shown" && step === "offer") return "reveal";
  if (event === "revealed" && step === "reveal") return "scope";
  if (event === "issued" && step === "scope") return "package";
  return undefined;
}

/**
 * Classifies a refusal during enrollment. The engine removes the session on any `pairing` refusal of the reveal call (a
 * reveal that does not match its commitment is not retried), so that one ends it too. Every other refusal is read as for
 * device pairing.
 */
export function classifyEnrollError(step: EnrollStep, code: string, message = ""): PairingFailure {
  const failure = classifyPairingError(code, message);
  return step === "reveal" && code === "pairing" ? { ...failure, ends: true } : failure;
}

/** The typed workload calls over an injected engine call. */
export function createWorkloadClient(call: EngineCall<WorkloadCommand>) {
  return {
    /** The connectors and the typed actions an agent can be given. */
    catalog: async () => (await call<{ connectors: ConnectorInfo[] }>("vault.workload.catalog")).connectors,
    list: () => call<{ workloads: Workload[]; revocation_seq: number }>("vault.workload.list"),
    /** 1: the machine's request in, the offer to carry back out. */
    begin: (request: WireMessage) => call<{ session: string; offer: WireMessage; label: string; expires_in: number }>("vault.workload.begin", { request }),
    /** 2: the machine's reveal in, the six digits to show out. */
    reveal: (session: string, reveal: WireMessage) => call<{ session: string; code: string; label: string }>("vault.workload.reveal", { session, reveal }),
    /** 3: the digits read off the machine and the scope chosen in; the package for the machine out. Nothing is issued unless the digits match. */
    issue: (input: IssueInput) => call<{ id: string; package: string; expires_at: number }>("vault.workload.issue", { ...input }),
    /** Revokes a workload. The answer is the signed revocation list to publish or to apply on the machine. */
    revoke: (id: string) => call<{ id: string; seq: number; document: string }>("vault.workload.revoke", { id }),
    /** The current signed revocation list. */
    revocations: () => call<{ seq: number; document: string }>("vault.workload.revocations"),
  };
}

export type WorkloadClient = ReturnType<typeof createWorkloadClient>;
