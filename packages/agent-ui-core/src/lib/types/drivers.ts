export type DriverKind =
  | "native"
  | "claude"
  | (string & {});
export type ExternalDriverKind = Exclude<DriverKind, "native">;

export type DriverLifecycle =
  | "unavailable"
  | "authentication_required"
  | "leased"
  | "starting"
  | "ready"
  | "running"
  | "waiting_for_approval"
  | "interrupted"
  | "completed"
  | "recovery_required"
  | "failed"
  | "stopped";

export type DriverGatewayState =
  | { state: "starting" }
  | { state: "ready" }
  | { state: "failed"; message: string };

export interface DriverVersion {
  executable: string;
  installed: boolean;
  binaryVersion: string | null;
  protocolVersion: string;
  schemaHash: string | null;
}

export interface DriverCapabilities {
  /** `<host slug>-mcp`. */
  transport: `${string}-mcp`;
  requiresLease: true;
  tools: { id: string; requiresApproval: boolean }[];
}

export interface DriverDiscovery {
  driverKind: ExternalDriverKind;
  installed: boolean;
  authRequired: boolean;
  lifecycle: "ready" | "unavailable" | "authentication_required";
  diagnostic: string | null;
  capabilities: DriverCapabilities;
  version: DriverVersion;
}

export interface DriverBindingStatus {
  bindingId: string;
  driverKind: ExternalDriverKind;
  lifecycle: Exclude<DriverLifecycle, "unavailable" | "authentication_required">;
  authRequired: boolean;
  diagnostic: string | null;
  /** Why the daemon says the binding cannot be used; absent on the agent-runtime route. */
  failureReason?: "unsupported_schema" | "lease_expired" | null;
  capabilities: DriverCapabilities;
  version: DriverVersion;
  vendorSessionId: string | null;
  vendorTurnId: string | null;
  running: boolean;
  gatewayState: DriverGatewayState;
  processGeneration: string | null;
}

export interface DriverSessionStatus {
  sessionId: string;
  driverKind: DriverKind;
  authRequired: boolean;
  lifecycle: "native" | "ready" | "authentication_required" | "not_resumed";
  drivers: DriverBindingStatus[];
}

export interface DriverLease {
  leaseId: string;
  bindingId: string;
  sessionId: string;
  driverKind: ExternalDriverKind;
  expiresAt: string;
  tools: string[];
  capabilityToken: string;
  mcp: Record<string, unknown>;
}

export type DriverSessionQuery = "contextUsage" | "sessionCost" | "models" | "mcpStatus";

export interface DriverModelReply {
  bindingId: string;
  model: string | null;
}

export interface DriverQueryReply {
  bindingId: string;
  query: DriverSessionQuery;
  answer: unknown;
}

export interface ClaudeSessionUsage {
  contextPercent?: number;
  contextTokens?: number;
  costUsd?: number;
  costText?: string;
}
