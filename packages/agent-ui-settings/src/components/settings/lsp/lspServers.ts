import type { LspServerDraft, LspWorkspaceServer } from "@rightkit/agent-ui-core/lib/types";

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
