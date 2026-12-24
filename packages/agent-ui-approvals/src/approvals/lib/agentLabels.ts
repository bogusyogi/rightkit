// Words and row shapes of agent settings. No React, no IPC.

import type { AgentAuditRow, AgentProfile } from "@rightkit/mail-ui/lib/ipc";
import { hostAppName } from "../../appName.js";
import { auditScope } from "./agentWire.js";

/** Every line the settings model chooses or composes. Override any entry with the app's own words. */
export interface AgentLabels {
  profiles: Record<AgentProfile, string>;
  /** Shown for an agent that may ask to send, and repeated in the confirmation that allows it. */
  sendNotice: string;
  noAgents: string;
  agentsDescription: string;
  active: string;
  revoked(when: string): string;
  noAccounts: string;
  noActivity: string;
  /** What a settings search matches for an agent's row. */
  agentSearchText(agent: string, scopes: readonly string[]): string;
  /** What a settings search matches for an account offered when pairing. */
  accountSearchText(account: string): string;
  confirmRevoke(agent: string): string;
  confirmSendProfile(agent: string, sendNotice: string): string;
  confirmClearExports: string;
  exportsCleared(count: number): string;
  fileTooLarge: string;
  confirmGiveFile(agent: string, file: string): string;
  fileSaved(savedAs: string, agent: string): string;
  fileSavedBlocked(savedAs: string, agent: string): string;
}

/** The wording of the packaged section. The product name is read when a line is used, not at import. */
export const defaultAgentLabels: AgentLabels = {
  profiles: {
    read_only: "Read only",
    draft: "Draft (can prepare drafts for you to send)",
    send_with_approval: "Send with approval (can ask to send drafts it made)",
  },
  get sendNotice() {
    return `This agent can ask to send mail. Nothing is sent until you approve each message in ${hostAppName()}.`;
  },
  noAgents: "No agents are paired. A paired agent can search and read mail in the accounts you choose.",
  agentsDescription:
    "A paired agent can search and read mail in the accounts you choose. An agent cannot delete mail, move it to Trash or Spam, or change your settings.",
  active: "active",
  revoked: (when) => `revoked ${when}`,
  noAccounts: "no accounts",
  noActivity: "No activity yet.",
  agentSearchText: (agent, scopes) => `agent ${agent} ${scopes.join(" ")}`,
  accountSearchText: (account) => `pair agent account ${account}`,
  confirmRevoke: (agent) => `Revoke "${agent}"? It will stop working at once.`,
  confirmSendProfile: (agent, sendNotice) => `Allow "${agent}" to ask to send mail? ${sendNotice}`,
  confirmClearExports: "Delete all files agents have exported from your mail? Your mail in Gmail is not touched.",
  exportsCleared: (count) => (count === 1 ? "Removed 1 exported file." : `Removed ${count} exported files.`),
  fileTooLarge: "That file is larger than 18 MB, the most one draft can carry.",
  confirmGiveFile: (agent, file) =>
    `Give ${agent} a copy of "${file}"? It will be able to attach it to drafts it makes. The original stays where it is.`,
  fileSaved: (savedAs, agent) => `Saved as ${savedAs}. Tell ${agent} to attach ${savedAs} to its draft.`,
  fileSavedBlocked: (savedAs, agent) =>
    `Saved as ${savedAs}, but this file type can run code, so ${agent} cannot attach it.`,
};

/** The defaults with the app's words over them. An entry left undefined keeps its default. */
export function agentLabels(overrides?: Partial<AgentLabels>): AgentLabels {
  const given = Object.entries(overrides ?? {}).filter(([, value]) => value !== undefined);
  return { ...defaultAgentLabels, ...(Object.fromEntries(given) as Partial<AgentLabels>) };
}

/** One row of the agent activity log, ready to draw. */
export function agentAuditEntry(row: AgentAuditRow) {
  return {
    id: row.id,
    time: new Date(row.at).toLocaleString(),
    agent: row.agent_name ?? "",
    account: auditScope(row) ?? "",
    action: row.method,
    result: row.outcome,
    details: row.detail ?? "",
  };
}
