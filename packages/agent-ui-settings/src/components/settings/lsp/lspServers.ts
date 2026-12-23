import type { LspServerDraft, LspServerStatus, LspWorkspaceServer } from "@rightkit/agent-ui-core/lib/types";

export function updateLspServer(draft: LspServerDraft[], index: number, patch: Partial<LspWorkspaceServer>): LspServerDraft[] {
  return draft.map((server, i) => (i === index ? { ...server, ...patch } : server));
}

export function addLspServer(draft: LspServerDraft[]): LspServerDraft[] {
  return [
    ...draft,
    {
      language: "rust",
      extensions: ["rs"],
      serverPath: "rust-analyzer",
      serverArgs: [],
      typed: true,
    },
  ];
}

export function removeLspServer(draft: LspServerDraft[], index: number): LspServerDraft[] {
  return draft.filter((_, i) => i !== index);
}

export function parseLspExtensions(value: string): string[] {
  return value
    .split(",")
    .map((ext) => ext.trim())
    .filter(Boolean);
}

export function parseLspServerArgs(value: string): string[] {
  return value.trim() ? value.trim().split(/\s+/) : [];
}

/** A file that could not be read is never saved over: its entries would be lost. */
export function canSaveLspServers(state: {
  pendingId: string | null;
  workspaceRoot: string;
  configError?: string | null;
}): boolean {
  return state.pendingId === null && Boolean(state.workspaceRoot.trim()) && !state.configError;
}

export function serversAwaitingApproval(servers: LspServerStatus[]): LspServerStatus[] {
  return servers.filter((server) => server.source === "approval-needed");
}
