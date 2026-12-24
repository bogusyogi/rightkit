import { useCallback, useEffect, useState } from "react";
import {
  cloudPlatformLabel,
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

/** A name that reduces to nothing, or no folder, cannot be added. */
export const canAddClaudeAccount = (name: string, folder: string): boolean =>
  Boolean(toClaudeAccountName(name)) && Boolean(folder.trim());

/** What identifies a found folder: its cloud platform first, else its signed-in email, else nothing. */
export function claudeFolderIdentity(folder: ClaudeFolder): string | null {
  return cloudPlatformLabel(folder.platform) ?? folder.email ?? null;
}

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

  const ready = Boolean(config) && !pending;
  const canAdd = (name: string, folder: string) => ready && canAddClaudeAccount(name, folder);

  const add = async (name: string, folder: string) => {
    if (!config || !canAdd(name, folder)) return;
    const accountName = toClaudeAccountName(name);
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

  return { accounts, found, label, setLabel, path, setPath, ready, canAdd, error, add, remove };
}
