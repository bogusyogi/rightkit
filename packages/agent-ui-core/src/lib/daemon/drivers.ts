import { hostAppSlug } from "../../appSlug.js";
import type {
  ClaudeSessionUsage,
  DaemonConfig,
  DriverBindingStatus,
  DriverDiscovery,
  DriverKind,
  DriverLease,
  DriverLifecycle,
  DriverModelReply,
  DriverQueryReply,
  DriverSessionQuery,
  DriverSessionStatus,
  ExternalDriverKind,
} from "../types.js";
import { requestDaemonApi } from "../generated/daemon-openapi.js";
import type { Attachment } from "./config-host.js";
import { daemonFetch } from "./transport.js";

export type { ClaudeSessionUsage };

const wireAttachments = (attachments?: Attachment[]) =>
  attachments?.length
    ? attachments.map(({ type, data, mimeType }) => ({ type, data, mimeType }))
    : undefined;

export function attachmentRefusal(error: unknown): string | null {
  const status = error instanceof Error ? / failed: (\d{3})\b/.exec(error.message)?.[1] : undefined;
  if (status === "413") return "Attachments are too large. Nothing was sent.";
  if (status === "400") return "Claude Code could not take these attachments. Nothing was sent.";
  return null;
}

const capabilityHeaders = (capabilityToken: string) => ({
  [`x-${hostAppSlug()}-capability-token`]: capabilityToken,
});

function agentRuntimeUrl(
  config: DaemonConfig,
  sessionId: string,
  agentId: string,
  action: string,
): URL {
  return new URL(
    `${config.url.replace(/\/+$/, "")}/sessions/${encodeURIComponent(sessionId)}/agents/${encodeURIComponent(agentId)}/runtime/${action}`,
  );
}

async function agentRuntimeRequest<T>(
  config: DaemonConfig,
  sessionId: string,
  agentId: string,
  action: string,
  body?: unknown,
): Promise<T> {
  const response = await daemonFetch(config, agentRuntimeUrl(config, sessionId, agentId, action), {
    method: body === undefined ? "GET" : "POST",
    headers: {
      ...(config.token ? { authorization: `Bearer ${config.token}` } : {}),
      ...(body === undefined ? {} : { "content-type": "application/json" }),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (!response.ok) throw new Error(`agentRuntime${action} failed: ${response.status}`);
  return (await response.json()) as T;
}

export function isCanonicalAgentRuntimeMissing(error: unknown): boolean {
  return (
    error instanceof Error &&
    /agentRuntime(?:open|prompt|resume|status) failed: 404$/.test(error.message)
  );
}

export function isCanonicalAgentRuntimeAlreadyOpen(error: unknown): boolean {
  return error instanceof Error && /agentRuntimeopen failed: 409$/.test(error.message);
}

export interface OpenAgentRuntimeRequest {
  providerId: ExternalDriverKind;
  modelId?: string;
  accountProfileId: string;
  role: string;
  worktreeId?: string;
  toolCeiling?: string[];
}

export async function openAgentRuntime(
  config: DaemonConfig,
  sessionId: string,
  agentId: string,
  request: OpenAgentRuntimeRequest,
): Promise<{ bindingId: string; vendorSessionId: string | null }> {
  return agentRuntimeRequest(config, sessionId, agentId, "open", {
    runtime: {
      kind: "authenticated_cli",
      providerId: request.providerId,
      modelId: request.modelId ?? null,
      accountProfileId: request.accountProfileId,
    },
    role: request.role,
    worktreeId: request.worktreeId,
    toolCeiling: request.toolCeiling ?? [],
  });
}

export function promptAgentRuntime(
  config: DaemonConfig,
  sessionId: string,
  agentId: string,
  text: string,
  requestLabel?: string,
  attachments?: Attachment[],
): Promise<{ accepted?: boolean }> {
  return agentRuntimeRequest(config, sessionId, agentId, "prompt", {
    text,
    requestLabel,
    attachments: wireAttachments(attachments),
  });
}

export function resumeAgentRuntime(
  config: DaemonConfig,
  sessionId: string,
  agentId: string,
): Promise<{ resumed: boolean }> {
  return agentRuntimeRequest(config, sessionId, agentId, "resume", {});
}

export async function discoverDriver(
  config: DaemonConfig,
  driverKind: ExternalDriverKind,
): Promise<DriverDiscovery> {
  return requestDaemonApi<DriverDiscovery>(config, "getDriversByKindDiscovery", {
    pathParams: { kind: driverKind },
  });
}

const DAEMON_API_ERROR_PATTERN = /^[A-Za-z0-9_]+ failed: (\d{3})$/;

export function describeDriverStatusError(error: unknown): {
  status: number | null;
  message: string;
} {
  if (error instanceof Error) {
    const match = DAEMON_API_ERROR_PATTERN.exec(error.message);
    if (match) {
      const status = Number(match[1]);
      if (status === 404) {
        return { status, message: "This session hasn't been resumed yet." };
      }
      if (status === 401) {
        return { status, message: "This session's driver access expired." };
      }
      return { status, message: "Driver status could not be loaded." };
    }
    return { status: null, message: error.message };
  }
  return { status: null, message: "Driver status could not be loaded." };
}

export type DriverRecoveryReason = "lost_process" | "unsupported_schema" | "lease_expired";

const SUPPORTED_DRIVER_PROTOCOL_VERSIONS = new Set(["app-server-jsonrpc", "stream-json"]);

export function describeDriverRecovery(
  binding: DriverBindingStatus | null,
  statusErrorCode: number | null,
): DriverRecoveryReason | null {
  if (statusErrorCode === 401) {
    return "lease_expired";
  }
  if (!binding) {
    return null;
  }
  if (binding.lifecycle === "recovery_required") {
    return "lost_process";
  }
  if (
    binding.lifecycle === "failed" &&
    !SUPPORTED_DRIVER_PROTOCOL_VERSIONS.has(binding.version.protocolVersion)
  ) {
    return "unsupported_schema";
  }
  return null;
}

export function isReconnectingBinding(binding: DriverBindingStatus | null): boolean {
  return (
    binding !== null &&
    (binding.lifecycle === "starting" || binding.lifecycle === "leased") &&
    binding.vendorSessionId !== null
  );
}

export interface DriverPollSnapshot {
  lifecycle: DriverLifecycle;
  vendorSessionId: string | null;
}

const RESUMABLE_PRIOR_LIFECYCLES = new Set<DriverLifecycle>([
  "interrupted",
  "recovery_required",
  "leased",
  "starting",
  "stopped",
]);
const RESUMED_TARGET_LIFECYCLES = new Set<DriverLifecycle>([
  "running",
  "ready",
  "waiting_for_approval",
]);

export function didResumeFromSnapshot(
  previous: DriverPollSnapshot | null,
  current: DriverPollSnapshot | null,
): boolean {
  return Boolean(
    previous &&
      current &&
      RESUMABLE_PRIOR_LIFECYCLES.has(previous.lifecycle) &&
      RESUMED_TARGET_LIFECYCLES.has(current.lifecycle) &&
      previous.vendorSessionId !== null &&
      previous.vendorSessionId === current.vendorSessionId,
  );
}

export async function getDriverStatus(
  config: DaemonConfig,
  sessionId: string,
): Promise<DriverSessionStatus> {
  try {
    const runtime = await agentRuntimeRequest<{
      providerId?: unknown;
      lifecycle?: unknown;
      vendorSessionId?: unknown;
      vendorTurnId?: unknown;
      diagnostic?: unknown;
      process?: { connected?: unknown; generation?: unknown };
    }>(config, sessionId, sessionId, "status");
    if (typeof runtime.providerId !== "string" || typeof runtime.lifecycle !== "string") {
      throw new Error("Agent runtime returned an invalid status response");
    }
    return {
      sessionId,
      driverKind: runtime.providerId,
      authRequired: false,
      lifecycle: "ready",
      drivers: [
        {
          bindingId: sessionId,
          driverKind: runtime.providerId,
          lifecycle: runtime.lifecycle as DriverBindingStatus["lifecycle"],
          authRequired: false,
          diagnostic: typeof runtime.diagnostic === "string" ? runtime.diagnostic : null,
          capabilities: { transport: `${hostAppSlug()}-mcp`, requiresLease: true, tools: [] },
          version: {
            executable: runtime.providerId,
            installed: true,
            binaryVersion: null,
            protocolVersion: "runtime-managed",
            schemaHash: null,
          },
          vendorSessionId:
            typeof runtime.vendorSessionId === "string" ? runtime.vendorSessionId : null,
          vendorTurnId: typeof runtime.vendorTurnId === "string" ? runtime.vendorTurnId : null,
          running: runtime.process?.connected === true,
          gatewayState: { state: runtime.process?.connected === true ? "ready" : "starting" },
          processGeneration:
            typeof runtime.process?.generation === "string" ? runtime.process.generation : null,
        },
      ],
    };
  } catch (error) {
    if (!isCanonicalAgentRuntimeMissing(error)) {
      throw error;
    }
    return requestDaemonApi<DriverSessionStatus>(config, "getSessionsByIdDriverStatus", {
      pathParams: { id: sessionId },
    });
  }
}

export async function issueDriverLease(
  config: DaemonConfig,
  sessionId: string,
  request: {
    driverKind: ExternalDriverKind;
    binaryVersion: string;
    schemaHash: string;
    tools?: string[];
    ttlSeconds?: number;
  },
): Promise<DriverLease> {
  return requestDaemonApi<DriverLease>(config, "postSessionsByIdDriverCapabilitiesLeases", {
    pathParams: { id: sessionId },
    body: request,
  });
}

export interface DriverModelOption {
  id: string;
  model: string;
  displayName: string;
  description?: string;
  isDefault?: boolean;
}

export async function listDriverModels(
  config: DaemonConfig,
  kind: ExternalDriverKind,
): Promise<{ models: DriverModelOption[]; source?: string }> {
  return requestDaemonApi(config, "getDriversByKindModels", {
    pathParams: { kind },
  });
}

export async function startDriver(
  config: DaemonConfig,
  sessionId: string,
  capabilityToken: string,
  bindingId: string,
  executable?: string,
  model?: string,
): Promise<{
  started: boolean;
  bindingId: string;
  driverKind: ExternalDriverKind;
  pid: number | null;
  binaryVersion: string;
}> {
  return requestDaemonApi(config, "postSessionsByIdDriverStart", {
    pathParams: { id: sessionId },
    headers: capabilityHeaders(capabilityToken),
    body: { bindingId, executable, model },
  });
}

export async function resumeDriver(
  config: DaemonConfig,
  sessionId: string,
  capabilityToken: string,
  bindingId: string,
  vendorSessionId: string,
): Promise<{ resumed: boolean; requestId: string | number }> {
  return requestDaemonApi(config, "postSessionsByIdDriverResume", {
    pathParams: { id: sessionId },
    headers: capabilityHeaders(capabilityToken),
    body: { bindingId, vendorSessionId },
  });
}

export async function stopDriver(
  config: DaemonConfig,
  sessionId: string,
  capabilityToken: string,
  bindingId: string,
): Promise<{ stopped: boolean }> {
  return requestDaemonApi(config, "postSessionsByIdDriverStop", {
    pathParams: { id: sessionId },
    headers: capabilityHeaders(capabilityToken),
    body: { bindingId },
  });
}

export async function promptDriver(
  config: DaemonConfig,
  sessionId: string,
  capabilityToken: string,
  bindingId: string,
  vendorSessionId: string,
  text: string,
  requestLabel?: string,
  attachments?: Attachment[],
): Promise<{ accepted: boolean; requestId: string | number }> {
  return requestDaemonApi(config, "postSessionsByIdDriverPrompt", {
    pathParams: { id: sessionId },
    headers: capabilityHeaders(capabilityToken),
    body: {
      bindingId,
      vendorSessionId,
      text,
      requestLabel,
      attachments: wireAttachments(attachments),
    },
  });
}

export async function interruptDriver(
  config: DaemonConfig,
  sessionId: string,
  capabilityToken: string,
  bindingId: string,
  vendorSessionId: string,
  vendorTurnId?: string | null,
): Promise<{ interrupted: boolean; requestId: string | number }> {
  return requestDaemonApi(config, "postSessionsByIdDriverInterrupt", {
    pathParams: { id: sessionId },
    headers: capabilityHeaders(capabilityToken),
    body: { bindingId, vendorSessionId, vendorTurnId },
  });
}

async function liveClaudeBindingId(
  config: DaemonConfig,
  sessionId: string,
): Promise<string | null> {
  const status = await requestDaemonApi<DriverSessionStatus>(config, "getSessionsByIdDriverStatus", {
    pathParams: { id: sessionId },
  });
  const binding = status.drivers?.find((row) => row.driverKind === "claude" && row.running);
  return binding?.bindingId ?? null;
}

export async function changeClaudeModel(
  config: DaemonConfig,
  sessionId: string,
  model: string,
): Promise<string | null> {
  try {
    const bindingId = await liveClaudeBindingId(config, sessionId);
    if (!bindingId) return null;
    await requestDaemonApi<DriverModelReply>(config, "postSessionsByIdDriverModel", {
      pathParams: { id: sessionId },
      body: { bindingId, model },
    });
    return "Claude Code model changed";
  } catch {
    return "Claude Code could not change the model for this session";
  }
}

async function queryClaudeSession(
  config: DaemonConfig,
  sessionId: string,
  bindingId: string,
  query: DriverSessionQuery,
): Promise<Record<string, unknown>> {
  const reply = await requestDaemonApi<DriverQueryReply>(config, "postSessionsByIdDriverQuery", {
    pathParams: { id: sessionId },
    body: { bindingId, query },
  });
  const answer = reply?.answer;
  return answer && typeof answer === "object" ? (answer as Record<string, unknown>) : {};
}

const finite = (value: unknown): number | undefined =>
  typeof value === "number" && Number.isFinite(value) && value >= 0 ? value : undefined;

export async function readClaudeSessionUsage(
  config: DaemonConfig,
  sessionId: string,
): Promise<ClaudeSessionUsage> {
  const bindingId = await liveClaudeBindingId(config, sessionId);
  if (!bindingId) return {};
  const [context, cost] = await Promise.all(
    (["contextUsage", "sessionCost"] as const).map((query) =>
      queryClaudeSession(config, sessionId, bindingId, query).catch(
        (): Record<string, unknown> => ({}),
      ),
    ),
  );
  const usage: ClaudeSessionUsage = {};
  const percentage = finite(context.percentage);
  if (percentage !== undefined) usage.contextPercent = percentage / 100;
  const totalTokens = finite(context.totalTokens);
  if (totalTokens !== undefined) usage.contextTokens = totalTokens;
  const costUsd = finite(cost.total_cost_usd) ?? finite(cost.totalCostUsd);
  if (costUsd !== undefined) usage.costUsd = costUsd;
  else if (typeof cost.text === "string" && cost.text.trim()) usage.costText = cost.text.trim();
  return usage;
}

export function driverKindForSession(kind?: DriverKind): DriverKind {
  return kind ?? "native";
}
