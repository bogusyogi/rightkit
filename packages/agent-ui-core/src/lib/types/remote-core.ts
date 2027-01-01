import type { DiagnosticsCheck, DiagnosticsStatus } from "./health-support.js";
import type { ContentTrust } from "./protocol-core.js";

export interface TeamDefinition {
  name: string;
  description?: string | null;
  members: string[];
  maxWorkers?: number | null;
  budgetUsd?: number | null;
}

export interface TeamListResponse {
  teamStorePath: string;
  teams: TeamDefinition[];
}

export interface MessageHistoryRow {
  id: string;
  createdAt: string;
  fromSessionId: string;
  targetSessionId?: string | null;
  channel: string;
  message: string;
  deliveryStatus: string;
  deliveredSessionIds: string[];
  error?: string | null;
}

export interface MessageListResponse {
  messageStorePath: string;
  messages: MessageHistoryRow[];
}

export interface MemoryEntryRow {
  id: string;
  tier: "Working" | "Episodic" | "Semantic";
  content: string;
  keywords: string[];
  score: number;
  createdAt: string;
  accessCount: number;
}

export interface MemoryListResponse {
  query: string;
  limit: number;
  count: number;
  entries: MemoryEntryRow[];
}

export interface NotificationRow {
  id: string;
  kind: string;
  title: string;
  body: string;
  source: string;
  scheduleId?: string | null;
  sessionId?: string | null;
  createdAt: string;
  read: boolean;
}

export interface NotificationListResponse {
  workspaceRoot: string;
  notificationStorePath: string;
  unreadCount: number;
  notifications: NotificationRow[];
}

export interface NotificationDismissResponse {
  dismissed: boolean;
  notification: NotificationRow;
}

/** A workspace a paired device may act in, and what it may do there. */
export interface DeviceScopeGrant {
  workspaceId: string;
  scopes: string[];
}

export interface DeviceRecord {
  id: string;
  name: string;
  pairedAtMs: number;
  lastSeenAtMs: number | null;
  scopes: DeviceScopeGrant[];
}

export interface PairingInvitation {
  pairingId: string;
  invitation: string;
  shortCode: string;
  expiresAtMs: number;
}

export interface PairingDecision {
  pairingId: string;
  state: "pending" | "approved" | "declined" | "expired";
}
