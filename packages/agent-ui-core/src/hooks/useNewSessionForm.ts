import { useState } from "react";
import { parseToolList } from "../lib/utils.js";

/** What a new-session form holds. An empty model or effort means the daemon's default. */
export interface NewSessionDraft<Effort extends string = string> {
  workspaceRoot: string;
  title: string;
  model: string;
  effort: "" | Effort;
  allowedTools: string;
  disallowedTools: string;
}

export function newSessionRequest<Effort extends string>(draft: NewSessionDraft<Effort>) {
  return {
    workspaceRoot: draft.workspaceRoot,
    title: draft.title,
    model: draft.model || undefined,
    allowedTools: parseToolList(draft.allowedTools),
    disallowedTools: parseToolList(draft.disallowedTools),
    effort: draft.effort || undefined,
  };
}

/** A session needs a folder, and only one is created at a time. */
export function canCreateSession(draft: { workspaceRoot: string }, pending: boolean): boolean {
  return !pending && draft.workspaceRoot.trim() !== "";
}

/** The draft of a new session, whether it is being created, and the request it becomes. */
export function useNewSessionForm<Effort extends string>(
  workspaceRoot: string,
  createSession: (request: ReturnType<typeof newSessionRequest<Effort>>) => Promise<unknown>,
  onCreated: () => void,
) {
  const [pending, setPending] = useState(false);
  const [draft, setDraft] = useState<NewSessionDraft<Effort>>(() => ({
    workspaceRoot,
    title: "",
    model: "",
    effort: "",
    allowedTools: "",
    disallowedTools: "",
  }));

  async function create() {
    setPending(true);
    try {
      await createSession(newSessionRequest(draft));
      onCreated();
    } finally {
      setPending(false);
    }
  }

  return { draft, setDraft, pending, canCreate: canCreateSession(draft, pending), create };
}
