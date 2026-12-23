import { forkSession, patchSession } from "@rightkit/agent-ui-core/lib/daemon";
import { buildHandoffSummary } from "@rightkit/agent-ui-core/lib/accounts/accounts";
import { useAccountSelectionStore } from "@rightkit/agent-ui-core/state/accountSelectionStore";
import { useComposerStore } from "@rightkit/agent-ui-core/state/composerStore";
import type { AppSurfaceInputs } from "./types.js";

export type SessionActionInputs = Pick<
  AppSurfaceInputs,
  | "config"
  | "selected"
  | "messages"
  | "setStatus"
  | "refresh"
  | "setSelectedId"
  | "setPane"
  | "deleteSessionById"
  | "newSession"
>;

export interface SessionActions {
  renameSession: (id: string, title: string) => void;
  archiveSession: (id: string, title: string) => void;
  forkSelectedSession: () => void;
  deleteSelectedSession: (id: string) => void;
  continueOnAccount: (accountId: string, cappedLabel: string) => void;
}

export function buildSessionActions(inputs: SessionActionInputs): SessionActions {
  const {
    config,
    selected,
    messages,
    setStatus,
    refresh,
    setSelectedId,
    setPane,
    deleteSessionById,
    newSession,
  } = inputs;

  const forkSelectedSession = () => {
    if (!config || !selected?.id) {
      setStatus("Select a session before forking");
      return;
    }
    void forkSession(config, selected.id)
      .then(async (forked) => {
        await refresh(config);
        setSelectedId(forked.id);
        setPane("session");
        setStatus(`Forked session: ${forked.title}`);
      })
      .catch((err: unknown) => {
        setStatus(err instanceof Error ? err.message : "Fork session failed");
      });
  };

  return {
    renameSession: (id: string, title: string) => {
      if (!config || !id) {
        setStatus("Select a session before renaming");
        return;
      }
      const nextTitle = title.trim();
      if (!nextTitle) {
        setStatus("Session title cannot be empty");
        return;
      }
      void patchSession(config, id, { title: nextTitle })
        .then(async () => {
          await refresh(config);
          setStatus(`Renamed session: ${nextTitle}`);
        })
        .catch((err: unknown) => {
          setStatus(err instanceof Error ? err.message : "Rename session failed");
        });
    },
    archiveSession: (id: string, title: string) => {
      if (!config || !id) {
        setStatus("Select a session before archiving");
        return;
      }
      void patchSession(config, id, { status: "archived" })
        .then(async () => {
          await refresh(config);
          if (selected?.id === id) setSelectedId(null);
          setStatus(`Archived session: ${title}`);
        })
        .catch((err: unknown) => {
          setStatus(err instanceof Error ? err.message : "Archive session failed");
        });
    },
    forkSelectedSession,
    deleteSelectedSession: (id: string) => void deleteSessionById(id),
    continueOnAccount: (accountId: string, cappedLabel: string) => {
      if (!config || !selected?.id) return;
      const handoff = buildHandoffSummary(messages, cappedLabel);
      void newSession(selected.workspaceRoot || undefined)
        .then(async (id) => {
          if (!id) return;
          await useAccountSelectionStore.getState().selectChatAccount(config, id, accountId, { threadStarted: false });
          useComposerStore.getState().setComposer(handoff);
          setStatus("Continuing on the selected account. Review the handoff and send.");
        })
        .catch((err: unknown) => {
          setStatus(err instanceof Error ? err.message : "Continue on account failed");
        });
    },
  };
}
