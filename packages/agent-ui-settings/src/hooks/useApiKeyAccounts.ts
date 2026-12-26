import { useCallback, useEffect, useState, type FormEvent } from "react";
import {
  addApiKeyAccount,
  fetchAccounts,
  removeApiKeyAccount,
  type Account,
} from "@rightkit/agent-ui-core/lib/accounts/accounts";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

export interface ApiKeyAccountLabels {
  addFailed: string;
  removeFailed: string;
}

const DEFAULT_LABELS: ApiKeyAccountLabels = {
  addFailed: "Could not add the API key",
  removeFailed: "Could not remove the API key",
};

/** Providers that take an API key account; the first is the form's default. */
export const API_KEY_PROVIDER_IDS = ["claude", "openai"] as const;

/**
 * API-key accounts. The key goes to the daemon once and is never read back, so
 * the field is write-only and clears as soon as the request is sent.
 */
export function useApiKeyAccounts(
  config: DaemonConfig | null | undefined,
  defaultProvider: string,
  labels: ApiKeyAccountLabels = DEFAULT_LABELS,
) {
  const [accounts, setAccounts] = useState<Account[]>([]);
  const [label, setLabel] = useState("");
  const [provider, setProvider] = useState(defaultProvider);
  const [apiKey, setApiKey] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    if (!config) return;
    try {
      setAccounts((await fetchAccounts(config)).filter((a) => a.kind === "api_key"));
    } catch {
      setAccounts([]);
    }
  }, [config]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!config || pending || !label.trim() || !apiKey.trim()) return;
    const key = apiKey;
    setApiKey("");
    setPending(true);
    setError(null);
    try {
      await addApiKeyAccount(config, { label: label.trim(), provider, apiKey: key });
      setLabel("");
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : labels.addFailed);
    } finally {
      setPending(false);
    }
  };

  const remove = async (account: Account) => {
    if (!config) return;
    setError(null);
    try {
      await removeApiKeyAccount(config, account.id);
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : labels.removeFailed);
    }
  };

  const canSubmit = !pending && Boolean(config) && Boolean(label.trim()) && Boolean(apiKey.trim());

  return { accounts, label, setLabel, provider, setProvider, apiKey, setApiKey, error, canSubmit, submit, remove };
}
