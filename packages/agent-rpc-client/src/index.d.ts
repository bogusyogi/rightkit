import { EventEmitter } from 'node:events';

export interface ApprovalRequest {
  toolCallId: string;
  tool: string;
  argumentsJson: string;
  riskLabel: string;
  proposedChange: string | null;
  policySource: string | null;
  effects: unknown | null;
  sessionId: string;
  timeoutSecs: number;
}

export type ApprovalDecision = boolean | { approved: boolean; remember?: 'session' | 'project' };

export interface AgentRpcOptions {
  binary: string;
  name?: string;
  args?: string[];
  cwd?: string;
  env?: Record<string, string>;
  approvals?: boolean;
  approvalTimeoutSecs?: number;
  onApproval?: (request: ApprovalRequest) => ApprovalDecision | Promise<ApprovalDecision>;
}

export interface PromptResult {
  status: 'completed' | 'failed' | 'interrupted';
  text: string;
}

export class AgentRpcError extends Error {
  code: number;
  rpcMessage: string;
}

export class AgentRpc extends EventEmitter {
  constructor(options: AgentRpcOptions);
  request(method: string, params?: unknown): Promise<any>;
  initialize(): Promise<any>;
  prompt(text: string): Promise<PromptResult>;
  abort(): Promise<{ aborting: boolean }>;
  ping(): Promise<Record<string, never>>;
  shutdown(): Promise<{ exitCode: number }>;
  close(options?: number | { timeoutMs?: number }): Promise<number | null>;
  on(event: 'event', listener: (params: Record<string, unknown>) => void): this;
  on(event: 'approval-request', listener: (params: ApprovalRequest) => void): this;
  on(event: 'approval-expired', listener: (params: { toolCallId: string; reason: string }) => void): this;
  on(event: string | symbol, listener: (...args: any[]) => void): this;
}
