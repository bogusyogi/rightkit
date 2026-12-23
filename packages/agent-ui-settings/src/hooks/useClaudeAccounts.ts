import { useCallback, useEffect, useState } from "react";
import {
  discoverClaudeFolders,
  fetchAccounts,
  linkClaudeFolder,
  unlinkClaudeFolder,
  type Account,
  type ClaudeFolder,
} from "@rightkit/agent-ui-core/lib/accounts/accounts";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

export const toClaudeAccountName = (text: string): string =>
  text
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9._-]+/g, "-")
    .replace(/^-+|-+$/g, "")
    .slice(0, 64);

export function useClaudeAccounts(
  config: DaemonConfig | null | undefined,
  messages: { addFailed: string; removeFailed: string },
) {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [found, setFound] = useState<ClaudeFolder[]>([]);
  const [label, setLabel] = useState("");
  const [path, setPath] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    if (!config) return;
    try {
      const all = await fetchAccounts(config);
      setAccounts(all.filter((a) => a.kind === "subscription" && a.provider === "claude"));
    } catch {
      setAccounts([]);
    }
    try {
      setFound((await discoverClaudeFolders(config)).filter((folder) => !folder.linked));
    } catch {
      setFound([]);
    }
  }, [config]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const add = async (name: string, folder: string) => {
    const accountName = toClaudeAccountName(name);
    if (!config || pending || !accountName || !folder.trim()) return;
    setPending(true);
    setError(null);
    try {
      await linkClaudeFolder(config, { label: accountName, path: folder.trim() });
      setLabel("");
      setPath("");
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : messages.addFailed);
    } finally {
      setPending(false);
    }
  };

  const remove = async (account: Account) => {
    if (!config) return;
    setError(null);
    try {
      await unlinkClaudeFolder(config, account.label);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : messages.removeFailed);
    }
  };

  return { accounts, found, label, setLabel, path, setPath, pending, error, add, remove };
}
