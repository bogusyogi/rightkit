import { useCallback, useEffect, useRef, useState } from "react";
import { usePersistedState } from "@rightkit/react-shell/react";
import {
  getHealth,
  getProviderKeyStatus,
  isTauriHost,
  DAEMON_CONFIG_KEY,
  saveProviderKey,
  removeProviderKey,
  startDaemon,
} from "@rightkit/agent-ui-core/lib/daemon";
import type { ProviderKeyStatus } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig, HealthResponse } from "@rightkit/agent-ui-core/lib/types";
import { createConnectionAttemptState } from "@rightkit/agent-ui-core/lib/connection/connectionAttemptState";
import {
  projectConnectionError,
  type ConnectionErrorProjection,
} from "@rightkit/agent-ui-core/lib/connection/connectionErrorProjection";
import { checkKeyFormat, hasProviderDraft, SETTINGS_PROVIDER_PRESETS } from "@rightkit/agent-ui-core/lib/providerPresets";
import type { KeyFormatCheck } from "@rightkit/agent-ui-core/lib/providerPresets";
import { classifyStatusForToast } from "@rightkit/agent-ui-core/lib/statusToast";
import { toast } from "@rightkit/react-shell";
import { writeStored } from "@rightkit/agent-ui-core/lib/failures";
import { setVisibleInterval } from "@rightkit/agent-ui-core/lib/visibleInterval";
import { hostAppSlug } from "../appSlug.js";

export const PROVIDER_OPTIONS = [
  {
    id: "openrouter",
    label: "OpenRouter",
    env: "OPENROUTER_API_KEY",
    required: false,
  },
  {
    id: "minimax",
    label: "MiniMax",
    env: "MINIMAX_API_KEY",
    required: false,
  },
  {
    id: "tinyfish",
    label: "TinyFish Search",
    env: "TINYFISH_API_KEY",
    required: false,
  },
];

export const FIRST_RUN_PROVIDER_IDS = new Set(["openrouter", "minimax"]);

export function onboardingModelKey(): string {
  return `${hostAppSlug()}.onboarding.preferredModel`;
}
export function conductorModelKey(): string {
  return `${hostAppSlug()}.conductorModel`;
}

const LOCAL_HEALTH_POLL_MS = 10_000;
const LOCAL_HEALTH_TIMEOUT_MS = 5_000;
const LOCAL_RELAUNCH_WINDOW_MS = 5 * 60_000;

export type EngineState = "connected" | "starting" | "stale" | "down";

function pendingEngineState(status: string): "starting" | "stale" | null {
  const lower = status.trim().toLowerCase();
  if (lower.includes("starting") || lower.includes("connecting")) return "starting";
  return lower.includes("stale") ? "stale" : null;
}

/** What the engine is doing: health decides first, then the words of the connection status. */
export function engineState(health: { ok: boolean } | null | undefined, status: string): EngineState {
  return health?.ok === true ? "connected" : pendingEngineState(status) ?? "down";
}

const STEADY_LABELS = new Set(["ready"]);
function isSteadyLabel(label: string) {
  return STEADY_LABELS.has(label.trim().toLowerCase());
}

export function hasProviderCredential(
  statuses: ProviderKeyStatus[],
  drafts: Record<string, string> = {},
): boolean {
  return Array.from(FIRST_RUN_PROVIDER_IDS).some(
    (providerId) =>
      statuses.some((row) => row.provider === providerId && row.configured) ||
      Boolean((drafts[providerId] ?? "").trim()),
  );
}

interface UseDaemonConnectionOptions {
  formatError: (error: unknown, fallback: string) => string;
  refresh: (config: DaemonConfig) => Promise<void>;
}

export function useDaemonConnection({ formatError, refresh }: UseDaemonConnectionOptions) {
  const [config, setConfig] = usePersistedState<DaemonConfig | null>(
    isTauriHost() ? null : DAEMON_CONFIG_KEY,
    null,
  );
  const [health, setHealth] = useState<HealthResponse | null>(null);
  const [connectionProjection, setConnectionProjection] =
    useState<ConnectionErrorProjection | null>(null);
  const [urlDraft, setUrlDraft] = useState(config?.url ?? "http://127.0.0.1:5057");
  const [tokenDraft, setTokenDraft] = useState(config?.token ?? "");
  const [status, setStatusRaw] = useState(
    config ? "Connecting..." : "Starting local engine...",
  );
  const [providerKeyStatuses, setProviderKeyStatuses] = useState<ProviderKeyStatus[]>([]);
  const [providerKeyDrafts, setProviderKeyDrafts] = useState<Record<string, string>>({});
  const [providerKeySaving, setProviderKeySaving] = useState<string | null>(null);
  const [providerKeyValidation, setProviderKeyValidation] = useState<
    Record<string, KeyFormatCheck>
  >({});
  const [onboardingModelDraft, setOnboardingModelDraft] = useState(() => {
    try {
      return localStorage.getItem(onboardingModelKey()) ?? "";
    } catch {
      return "";
    }
  });
  const [showAdvancedConnect, setShowAdvancedConnect] = useState(
    new URLSearchParams(window.location.search).get("advanced") === "1",
  );
  const transientTimer = useRef<number | null>(null);
  const lastStatusRef = useRef<string | null>(null);
  const setStatus = useCallback((next: string) => {
    if (lastStatusRef.current === next) return;
    lastStatusRef.current = next;
    setStatusRaw(next);
    const toastVariant = classifyStatusForToast(next);
    if (toastVariant) toast(next, toastVariant);
    if (typeof window === "undefined") return;
    if (transientTimer.current !== null) {
      window.clearTimeout(transientTimer.current);
      transientTimer.current = null;
    }
    if (isSteadyLabel(next) || pendingEngineState(next)) return;
    const lower = next.trim().toLowerCase();
    if (
      lower.includes("reloading") ||
      lower.includes("failed") ||
      lower.includes("unavailable") ||
      lower.includes("error") ||
      lower.includes("choose a workspace") ||
      lower.includes("add at least one provider")
    ) {
      return;
    }
    transientTimer.current = window.setTimeout(() => {
      setStatusRaw("Ready");
      transientTimer.current = null;
    }, 5000);
  }, []);
  const autoStartAttempted = useRef(false);
  const latest = useRef({ config, refreshWithAttempt, launchDaemon, refreshProviderKeyStatus });
  const connectionAttempts = useRef(createConnectionAttemptState<void, DaemonConfig | undefined>());

  function beginConnectionAttempt() {
    connectionAttempts.current.invalidate();
    setConnectionProjection(null);
    return connectionAttempts.current.startAttempt();
  }

  function connectionTarget(nextConfig: DaemonConfig): "local" | "remote" {
    try {
      const hostname = new URL(nextConfig.url).hostname.toLowerCase();
      return hostname === "127.0.0.1" || hostname === "localhost" || hostname === "::1"
        ? "local"
        : "remote";
    } catch {
      return "local";
    }
  }

  async function refreshWithAttempt(nextConfig: DaemonConfig) {
    const attempt = beginConnectionAttempt();
    const refreshPromise = Promise.resolve()
      .then(() => refresh(nextConfig))
      .then(() => undefined);
    if (!connectionAttempts.current.setPromise(attempt, refreshPromise)) return;
    try {
      await refreshPromise;
      if (connectionAttempts.current.isCurrentAttempt(attempt)) {
        setConnectionProjection(null);
      }
    } catch (err) {
      if (!connectionAttempts.current.isCurrentAttempt(attempt)) return;
      const projection = projectConnectionError(err, connectionTarget(nextConfig));
      setConnectionProjection(projection);
      setStatus(projection.message);
    } finally {
      connectionAttempts.current.clearPromiseForAttempt(attempt);
    }
  }

  latest.current = { config, refreshWithAttempt, launchDaemon, refreshProviderKeyStatus };

  useEffect(() => {
    const current = latest.current;
    if (current.config) {
      void current.refreshWithAttempt(current.config);
      return () => {
        connectionAttempts.current.invalidate();
      };
    }

    if (autoStartAttempted.current) return;
    autoStartAttempted.current = true;

    if (isTauriHost()) {
      void current.launchDaemon();
    } else {
      setStatus("Local engine unavailable");
    }
    return () => {
      connectionAttempts.current.invalidate();
    };
  }, [setStatus]);

  useEffect(() => {
    if (isTauriHost() && config) {
      void latest.current.refreshProviderKeyStatus(config);
    }
  }, [config]);

  const lastAutoRelaunchAt = useRef<number | null>(null);
  const connectionShownRef = useRef(false);
  connectionShownRef.current = connectionProjection !== null;
  const launchedUrlRef = useRef<string | null>(null);
  const localConfig = config && config.url === launchedUrlRef.current ? config : null;

  useEffect(() => {
    if (!isTauriHost() || !localConfig) return;
    const nextConfig = localConfig;
    let cancelled = false;
    let checking = false;
    let failures = 0;
    let checkTimer: number | undefined;

    const recordFailure = (error: unknown) => {
      failures += 1;
      if (failures < 2) return;
      failures = 0;
      const now = performance.now();
      const last = lastAutoRelaunchAt.current;
      if (last === null || now - last >= LOCAL_RELAUNCH_WINDOW_MS) {
        lastAutoRelaunchAt.current = now;
        setStatus("The local engine stopped. Restarting it...");
        void latest.current.launchDaemon();
        return;
      }
      setHealth(null);
      setConnectionProjection(projectConnectionError(error, "local"));
    };

    const check = () => {
      if (cancelled || checking) return;
      if (connectionAttempts.current.getPromise() !== null || connectionShownRef.current) return;
      checking = true;
      const deadline = new Promise<never>((_, reject) => {
        checkTimer = window.setTimeout(() => {
          reject(new Error("Local engine health check timed out"));
        }, LOCAL_HEALTH_TIMEOUT_MS);
      });
      void Promise.race([getHealth(nextConfig), deadline]).then(
        () => {
          checking = false;
          window.clearTimeout(checkTimer);
          if (!cancelled) failures = 0;
        },
        (error: unknown) => {
          checking = false;
          window.clearTimeout(checkTimer);
          if (!cancelled) recordFailure(error);
        },
      );
    };

    const stopPolling = setVisibleInterval(check, LOCAL_HEALTH_POLL_MS);
    return () => {
      cancelled = true;
      window.clearTimeout(checkTimer);
      stopPolling();
    };
  }, [localConfig, setStatus]);

  function applyConfig(next: DaemonConfig) {
    connectionAttempts.current.invalidate();
    setConnectionProjection(null);
    setConfig(next);
    setUrlDraft(next.url);
    setTokenDraft(next.token);
  }

  function applyLaunchedConfig(next: DaemonConfig) {
    launchedUrlRef.current = next.url;
    applyConfig(next);
  }

  function connectToLaunched(next: DaemonConfig) {
    launchedUrlRef.current = next.url;
    connectTo(next);
  }

  function connectTo(next: DaemonConfig) {
    if (next.url !== launchedUrlRef.current) launchedUrlRef.current = null;
    applyConfig(next);
    void refreshWithAttempt(next);
  }

  function connect() {
    connectTo({ url: urlDraft.trim(), token: tokenDraft.trim() });
  }

  /** Retry after a failure: reconnect to the known engine, else start the local one. */
  function retryConnection() {
    if (config) connectTo(config);
    else void launchDaemon();
  }

  async function launchDaemon() {
    const attempt = beginConnectionAttempt();
    try {
      setStatus("Starting local engine...");
      const startPromise = Promise.resolve().then(() => startDaemon());
      if (!connectionAttempts.current.setPromise(attempt, startPromise)) return;
      const next = await startPromise;
      if (!connectionAttempts.current.isCurrentAttempt(attempt)) return;
      applyLaunchedConfig(next);
      void refreshProviderKeyStatus(next);
      await refreshWithAttempt(next);
    } catch (err) {
      if (!connectionAttempts.current.isCurrentAttempt(attempt)) return;
      setHealth(null);
      const projection = projectConnectionError(err, "local");
      setConnectionProjection(projection);
      setStatus(projection.message);
    } finally {
      connectionAttempts.current.clearPromiseForAttempt(attempt);
    }
  }

  async function maybeLaunchAfterRefreshFailure() {
    if (!isTauriHost() || autoStartAttempted.current) return false;
    autoStartAttempted.current = true;
    await launchDaemon();
    return true;
  }

  async function refreshProviderKeyStatus(nextConfig = config) {
    if (!nextConfig) return;
    try {
      setProviderKeyStatuses(
        await Promise.all(
          PROVIDER_OPTIONS.map((provider) => getProviderKeyStatus(nextConfig, provider.id)),
        ),
      );
    } catch {
      setProviderKeyStatuses([]);
    }
  }

  function validateProviderKeyDraft(providerId: string, value: string) {
    const preset = SETTINGS_PROVIDER_PRESETS.find((row) => row.id === providerId);
    if (!preset) return;
    setProviderKeyValidation((current) => ({
      ...current,
      [providerId]: checkKeyFormat(preset, value),
    }));
  }

  const setOnboardingModel = useCallback((modelId: string) => {
    setOnboardingModelDraft(modelId);
    writeStored(onboardingModelKey(), modelId);
    writeStored(conductorModelKey(), modelId);
  }, []);

  async function saveProviderKeysAndContinue(): Promise<boolean> {
    if (!config) {
      setStatus("Local engine unavailable");
      return false;
    }

    const providersToSave = PROVIDER_OPTIONS.map((provider) => ({
      provider: provider.id,
      key: (providerKeyDrafts[provider.id] ?? "").trim(),
    })).filter(({ key }) => key.length > 0);

    if (providersToSave.length === 0) {
      return true;
    }

    try {
      setProviderKeySaving("onboarding");
      const saved = await Promise.all(
        providersToSave.map(({ provider, key }) => saveProviderKey(config, provider, key)),
      );
      setProviderKeyStatuses((rows) => [
        ...rows.filter((row) => !saved.some((savedRow) => savedRow.provider === row.provider)),
        ...saved,
      ]);
      for (const { provider, key } of providersToSave) {
        validateProviderKeyDraft(provider, key);
      }
      setProviderKeyDrafts({});
      return true;
    } catch (err) {
      setStatus(formatError(err, "Could not save provider key"));
      return false;
    } finally {
      setProviderKeySaving(null);
    }
  }

  /** Lets a setup step move on, saving first any key that was typed and not saved. */
  async function saveUnsavedProviderKeys(): Promise<boolean> {
    return !hasProviderDraft(providerKeyDrafts) || (await saveProviderKeysAndContinue());
  }

  async function saveProviderKeyDraft(provider: string) {
    if (!config) {
      setStatus("Local engine unavailable");
      return;
    }
    const key = (providerKeyDrafts[provider] ?? "").trim();
    const preset = SETTINGS_PROVIDER_PRESETS.find((row) => row.id === provider);
    if (!preset || !key) {
      setStatus("Enter a provider key first");
      return;
    }
    const check = checkKeyFormat(preset, key);
    setProviderKeyValidation((current) => ({ ...current, [provider]: check }));
    if (check.status !== "valid") {
      setStatus(check.message || "Provider key is invalid");
      return;
    }

    try {
      setProviderKeySaving(provider);
      const saved = await saveProviderKey(config, provider, key);
      setProviderKeyStatuses((rows) => [...rows.filter((row) => row.provider !== provider), saved]);
      setProviderKeyDrafts((drafts) => ({ ...drafts, [provider]: "" }));
      setStatus(`${preset.label} key saved securely`);
    } catch (err) {
      setStatus(formatError(err, `Could not save ${preset.label} key`));
    } finally {
      setProviderKeySaving(null);
    }
  }

  async function removeProviderKeyDraft(provider: string) {
    if (!config) {
      setStatus("Local engine unavailable");
      return false;
    }
    const preset = SETTINGS_PROVIDER_PRESETS.find((row) => row.id === provider);
    try {
      setProviderKeySaving(provider);
      const cleared = await removeProviderKey(config, provider);
      setProviderKeyStatuses((rows) => [
        ...rows.filter((row) => row.provider !== provider),
        cleared,
      ]);
      setProviderKeyDrafts((drafts) => ({ ...drafts, [provider]: "" }));
      setStatus(`${preset?.label ?? provider} key removed`);
    } catch (err) {
      setStatus(formatError(err, `Could not remove ${preset?.label ?? provider} key`));
    } finally {
      setProviderKeySaving(null);
    }
  }

  useEffect(() => {
    return () => {
      if (transientTimer.current !== null && typeof window !== "undefined") {
        window.clearTimeout(transientTimer.current);
      }
    };
  }, []);

  return {
    config,
    applyLaunchedConfig,
    health,
    setHealth,
    connectionProjection,
    status,
    setStatus,
    urlDraft,
    setUrlDraft,
    tokenDraft,
    setTokenDraft,
    showAdvancedConnect,
    setShowAdvancedConnect,
    providerKeyStatuses,
    providerKeyDrafts,
    setProviderKeyDrafts,
    providerKeySaving,
    providerKeyValidation,
    validateProviderKeyDraft,
    onboardingModelDraft,
    setOnboardingModel,
    connect,
    connectTo,
    connectToLaunched,
    launchDaemon,
    maybeLaunchAfterRefreshFailure,
    saveProviderKeysAndContinue,
    saveUnsavedProviderKeys,
    retryConnection,
    saveProviderKeyDraft,
    removeProviderKeyDraft,
  };
}
