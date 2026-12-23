import { useAccounts } from "@rightkit/agent-ui-hooks/hooks/useAccounts";
import { useRateLimitStore } from "@rightkit/agent-ui-core/state/rateLimitStore";

/**
 * Accounts for the shell: the composer's picker, the selected session's rate limit and the moves
 * onto another account. `unnamedAccountLabel` names an account the list no longer holds.
 */
export function useShellAccounts({
  config,
  sessionId,
  workspaceRoot,
  threadStarted,
  continueOnAccount,
  unnamedAccountLabel,
}: {
  config: Parameters<typeof useAccounts>[0];
  sessionId: string | null;
  workspaceRoot: string;
  threadStarted: boolean;
  continueOnAccount: (accountId: string, cappedLabel: string) => void;
  unnamedAccountLabel: string;
}) {
  const state = useAccounts(config, sessionId, workspaceRoot.trim() || null);
  const rateLimit = useRateLimitStore((s) => (sessionId ? (s.bySession[sessionId] ?? null) : null));
  return {
    accounts: state.accounts,
    homeConflict: state.homeConflict,
    dismissHomeConflict: state.dismissHomeConflict,
    rateLimit,
    picker:
      state.accounts.length > 0
        ? {
            accounts: state.accounts,
            selectedAccountId: state.selectedAccountId,
            projectDefaultAccountId: state.projectDefaultAccountId,
            onSelectAccount: (accountId: string) => state.selectAccount(accountId, { threadStarted }),
            onSetProjectDefault: state.setProjectDefault,
          }
        : undefined,
    continueFromRateLimit: (accountId: string) => {
      if (rateLimit) continueOnAccount(accountId, rateLimit.account);
    },
    startNewSessionOnAccount: (accountId: string) => {
      continueOnAccount(
        accountId,
        state.accounts.find((a) => a.id === state.selectedAccountId)?.label ?? unnamedAccountLabel,
      );
      state.dismissHomeConflict();
    },
  };
}
