import type { InferenceSelection } from "./inference.js";
import type { ApprovalEffects } from "./protocol-events.js";

export type WorkspaceTrustLevel = "untrusted" | "trusted" | "sandboxed" | "locked";

export interface WorkspaceTrustStatus {
  workspaceRoot: string;
  trust: WorkspaceTrustLevel;
  trusted: boolean;
  requiresTrust: boolean;
  approvedBy?: string | null;
  updatedAt?: string | null;
  storePath?: string;
}

export interface AwaySummary {
  sessionId: string;
  sinceIndex: number;
  nextIndex: number;
  messageCount: number;
  userMessages: number;
  assistantMessages: number;
  toolResults: number;
  errorCount: number;
  latestAt: string;
  hasActivity: boolean;
  bullets: string[];
}

export type ChatStateName =
  | "working"
  | "needs_approval"
  | "asked_question"
  | "finished_unread"
  | "finished_seen"
  | "stopped"
  | "scheduled"
  | "new";

export interface SessionChatState {
  state: ChatStateName;
  detail: string;
  needsYou: boolean;
  pendingApprovals: number;
  pendingQuestions: number;
  since: string | null;
  seenAt: string | null;
}

export type SessionGoalPhase = "plan" | "build" | "verify" | "done" | "blocked" | "paused";

export interface SessionGoal {
  text: string;
  status: string;
  phase: SessionGoalPhase;
  now: string | null;
  next: string | null;
  stepsDone: number;
  stepsTotal: number;
  verification?: string | null;
  startedAt: string | null;
}

export interface SessionAccount {
  accountId: string;
  label: string | null;
  provider: string | null;
  email: string | null;
  source: string | null;
  from: "session" | "project";
  unavailable?: boolean;
}

export interface SessionRow {
  providerId?: string | null;
  turnActive?: boolean;
  id: string;
  title: string;
  preview?: string | null;
  model: string;
  inferenceSelection?: InferenceSelection | null;
  workspaceRoot: string;
  createdAt: string;
  updatedAt: string;
  hasHistory?: boolean;
  status?: string;
  role?: string;
  parentSessionId?: string;
  forkedFromSessionId?: string | null;
  safeMode?: boolean;
  /** The live mode, or the one a stored session resumes in. */
  permissionMode?: "plan" | "ask" | "accept-edits" | "auto-safe" | "bypass" | null;
  tags?: string[];
  allowedTools?: string[];
  disallowedTools?: string[];
  toolset?: string | null;
  activeSkills?: string[];
  executionBackend?: string | null;
  executionWorkspaceId?: string | null;
  executionNetworkProfile?: string | null;
  driverKind?: DriverKind;
  mcpChannel?: string;
  specId?: string | null;
  workspaceTrust?: WorkspaceTrustLevel;
  effort?: "low" | "medium" | "high" | null;
  thinkingBudgetTokens?: number | null;
  disableThinking?: boolean;
  costUsd?: number | null;
  costBilled?: boolean;
  chatState?: SessionChatState | null;
  goal?: SessionGoal | null;
  account?: SessionAccount | null;
}

export interface DispatchDecision {
  strategy: "direct" | "multi-agent" | string;
  rationale: string;
}

export interface ToolsetProfile {
  id: string;
  name: string;
  description: string;
  allowedTools: string[];
  disallowedTools: string[];
  readOnly: boolean;
  defaultBehavioralSkills: string[];
}

export interface SettingsToolsetsResponse {
  workspaceRoot: string;
  path: string;
  configured: ToolsetProfile[];
  effective: ToolsetProfile[];
}

export interface SaveToolsetRequest {
  name?: string;
  description?: string;
  allowedTools?: string[];
  disallowedTools?: string[];
  readOnly?: boolean;
  defaultBehavioralSkills?: string[];
}

export interface ToolGatewayToolStatus {
  id: string;
  available: boolean;
}

export interface ToolGatewayStatus {
  id: string;
  name: string;
  toolset: string;
  description: string;
  status: string;
  provider: string;
  secretStatus: string;
  tools: ToolGatewayToolStatus[];
}

export interface ToolGatewaySnapshot {
  gateways: ToolGatewayStatus[];
}
import type { DriverKind } from "./drivers.js";

export interface PendingApprovalRow {
  toolCallId: string;
  toolName: string;
  command?: string | null;
  arguments?: unknown;
  requestedAt?: string;
  reason?: string | null;
  policySource?: string | null;
  proposedChange?: string | null;
  effects?: ApprovalEffects | null;
  network?: unknown;
}

export interface SessionPendingResponse {
  approvals: PendingApprovalRow[];
  questions: unknown[];
  plans: string[];
  elicitations: string[];
}

export type ApprovalRememberScope = "session" | "project";

export interface ToolApprovalReply {
  resolved: boolean;
  approved: boolean;
  ok: boolean;
  remembered?: {
    scope: ApprovalRememberScope;
    rule?: string;
    patterns?: string[];
    description: string;
  } | null;
  notRemembered?: string | null;
}

export type TranscriptStepKind = "read" | "search" | "edit" | "run" | "agent" | "other";

export interface TranscriptStep {
  toolCallId: string;
  toolName: string;
  label: string;
  kind: TranscriptStepKind;
  turnIndex: number;
  startedAt: string | null;
  endedAt: string | null;
  durationMs: number | null;
  isError: boolean;
  command?: string | null;
  exitCode?: number | null;
}

export interface TranscriptTurnTests {
  runner: string;
  passed: number;
  failed: number;
  skipped: number;
  outcome: "passed" | "failed" | string;
  words: string;
}

export interface TranscriptTurnRollup {
  turnIndex: number;
  steps: number;
  failed: number;
  durationMs: number | null;
  kinds: Partial<Record<TranscriptStepKind, number>>;
  tests: TranscriptTurnTests | null;
}

export interface TranscriptStepsResponse {
  sessionId: string;
  steps: TranscriptStep[];
  turns: TranscriptTurnRollup[];
}

export interface SessionAgentRow {
  subSessionId: string;
  role: string;
  label?: string;
  status: string;
  model?: string | null;
  provider?: string | null;
  costUsd: number | null;
  tokensIn?: number;
  tokensOut?: number;
  toolUses?: number;
  elapsedMs?: number;
  lastTools?: string[];
}

export interface SessionAgentRoster {
  main: SessionAgentRow | null;
  agents: SessionAgentRow[];
  totalCostUsd: number | null;
  costKnown: boolean;
}

/** What a folder trust gate needs from its host. */
export interface WorkspaceTrustGateProps {
  workspaceRoot: string;
  trust: WorkspaceTrustStatus;
  pending: WorkspaceTrustLevel | null;
  onSetWorkspaceTrust: (trust: WorkspaceTrustLevel) => void;
}
