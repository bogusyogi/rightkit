import { useCallback, useEffect, useRef, useState } from "react";
import {
  accountHomeConflict,
  fetchAccounts,
  type Account,
  type AccountHomeConflict,
} from "@rightkit/agent-ui-core/lib/accounts/accounts";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import { useAccountSelectionStore } from "@rightkit/agent-ui-core/state/accountSelectionStore";

export function useAccounts(
  config: DaemonConfig | null,
  sessionId: string | null,
  project: string | null,
) {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [homeConflict, setHomeConflict] = useState<AccountHomeConflict | null>(null);
  const chatAccount = useAccountSelectionStore((s) => (sessionId ? s.chat[sessionId] : undefined));
  const projectAccount = useAccountSelectionStore((s) => (project ? s.project[project] : undefined));

  useEffect(() => {
    if (!config) {
      setAccounts([]);
      return;
    }
    let cancelled = false;
    void fetchAccounts(config)
      .then((list) => {
        if (!cancelled) setAccounts(list);
      })
      .catch(() => {
        if (!cancelled) setAccounts([]);
      });
    void useAccountSelectionStore
      .getState()
      .syncFromDaemon(config, sessionId, project)
      .catch(() => {
      });
    return () => {
      cancelled = true;
    };
  }, [config, sessionId, project]);

  const conflictSessionRef = useRef(sessionId);
  useEffect(() => {
    if (conflictSessionRef.current === sessionId) return;
    conflictSessionRef.current = sessionId;
    setHomeConflict(null);
  }, [sessionId]);

  const selectAccount = useCallback(
    (accountId: string, options?: { threadStarted?: boolean }) => {
      if (!config || !sessionId) return;
      setHomeConflict(null);
      void useAccountSelectionStore
        .getState()
        .selectChatAccount(config, sessionId, accountId, options)
        .catch((error: unknown) => {
          const conflict = accountHomeConflict(error);
          if (conflict) {
            setHomeConflict({ ...conflict, requestedAccountId: conflict.requestedAccountId ?? accountId });
            return;
          }
          console.warn("Account selection failed", error);
        });
    },
    [config, sessionId],
  );

  const dismissHomeConflict = useCallback(() => setHomeConflict(null), []);

  const setProjectDefault = useCallback(
    (accountId: string) => {
      if (!config || !project) return;
      void useAccountSelectionStore
        .getState()
        .selectProjectDefault(config, project, accountId)
        .catch((error: unknown) => console.warn("Project default failed", error));
    },
    [config, project],
  );

  return {
    accounts,
    selectedAccountId: chatAccount ?? projectAccount ?? null,
    projectDefaultAccountId: projectAccount ?? null,
    selectAccount,
    setProjectDefault,
    homeConflict,
    dismissHomeConflict,
  };
}
