import { useCallback, useEffect, useState } from "react";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

export type ContextStatusResponse = {
  schemaVersion?: string;
  state?: string;
  reason?: string;
  source?: string;
  contextDegraded?: boolean;
  degradedReason?: string | null;
  host?: string;
  snapshot?: Record<string, unknown>;
};

export type ContextStatusView = {
  state: string;
  reason: string | null;
  degradedReason: string | null;
  host: string | null;
  rows: Array<{ key: string; value: string }>;
};

/** The hosts CodeRight knows how to name in a context status reply. */
export const CONTEXT_HOSTS: readonly string[] = ["pulse", "coderight", "none"];

export function contextStateLabel(state: string): string {
  return state.charAt(0).toUpperCase() + state.slice(1);
}

const MAX_ROWS = 24;
const MAX_VALUE_CHARS = 160;

function scalarText(value: unknown): string | null {
  if (typeof value === "string") return value.slice(0, MAX_VALUE_CHARS);
  if (typeof value === "number" || typeof value === "boolean") return String(value);
  return null;
}

function hostText(value: unknown, hosts: readonly string[]): string | null {
  return typeof value === "string" && hosts.includes(value) ? value : null;
}

/** Normalise the engine's context status reply; only hosts named by the caller are reported. */
export function contextStatusView(
  response: ContextStatusResponse | null,
  hosts: readonly string[],
): ContextStatusView {
  const state = response?.state?.trim() ? response.state : "unavailable";
  const rows: Array<{ key: string; value: string }> = [];
  for (const [key, value] of Object.entries(response?.snapshot ?? {})) {
    const text = scalarText(value);
    if (text !== null && rows.length < MAX_ROWS) rows.push({ key, value: text });
  }
  return {
    state,
    reason: response?.reason ?? null,
    degradedReason: response?.degradedReason ?? null,
    host: hostText(response?.host, hosts),
    rows,
  };
}

/** Load the context status from the engine, on mount and on demand. */
export function useContextStatus(config: DaemonConfig | null) {
  const [status, setStatus] = useState<ContextStatusResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const load = useCallback(async () => {
    if (!config) {
      setStatus(null);
      setError("Daemon connection is unavailable");
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const headers = config.token ? { authorization: `Bearer ${config.token}` } : undefined;
      const response = await fetch(`${config.url.replace(/\/+$/, "")}/runtime/context/status`, {
        headers,
      });
      if (!response.ok) throw new Error(`Context status returned ${response.status}`);
      setStatus((await response.json()) as ContextStatusResponse);
    } catch (reason) {
      setStatus(null);
      setError(reason instanceof Error ? reason.message : "Context status unavailable");
    } finally {
      setLoading(false);
    }
  }, [config]);

  useEffect(() => {
    void load();
  }, [load]);

  return { status, error, loading, load } as const;
}
