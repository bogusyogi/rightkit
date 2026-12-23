import type { LspWorkspaceServer } from "@rightkit/agent-ui-core/lib/types";

export function updateLspServer(draft: LspWorkspaceServer[], index: number, patch: Partial<LspWorkspaceServer>): LspWorkspaceServer[] {
  return draft.map((server, i) => (i === index ? { ...server, ...patch } : server));
}

export function addLspServer(draft: LspWorkspaceServer[]): LspWorkspaceServer[] {
  return [
    ...draft,
    {
      language: "rust",
      extensions: ["rs"],
      serverPath: "rust-analyzer",
      serverArgs: [],
    },
  ];
}

export function removeLspServer(draft: LspWorkspaceServer[], index: number): LspWorkspaceServer[] {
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
