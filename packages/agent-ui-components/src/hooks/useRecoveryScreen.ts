import { projectConnectionError } from "@rightkit/agent-ui-core/lib/connection/connectionErrorProjection";
import {
  formatRecoveryHost,
  getRecoveryConfig,
  resolveRecoveryNextStep,
  type RecoveryVariant,
} from "@rightkit/agent-ui-core/lib/connection/recovery/recoveryPolicy";
import { useCallback, useEffect, useRef, useState } from "react";
import type { FormEvent } from "react";

export interface UseRecoveryScreenOptions<Config> {
  variant: RecoveryVariant;
  showRemoteForm: boolean;
  detail?: string;
  isRetrying: boolean;
  onRetry?: () => void;
  onChooseRemote?: () => void;
  onCloseRemoteForm?: () => void;
  onSwitchToLocalFromRemote?: () => void;
  onEnterLocalSetup?: () => void;
  onSubmitRemote?: (url: string, label: string) => void;
  onRestarted?: (next: Config) => void;
  /** Whether this host can restart the local engine itself. */
  canRestart: () => boolean;
  restart: () => Promise<Config>;
}

export interface ConnectionRecoveryOptions<Config> {
  config: Config | null;
  health: unknown | null;
  projection: { recoveryVariant?: RecoveryVariant | null; detail?: string } | null | undefined;
  retryConnection: () => void;
  connectToLaunched: (next: Config) => void;
  launchDaemon: () => unknown;
  connectTo: (config: { url: string; token: string }) => unknown;
}

/**
 * What a shell shows about its engine connection: whether the engine is ready, and, while a failed connection has
 * nothing healthy to show, what its recovery screen is given. The remote form closes once it is used.
 */
export function connectionRecovery<Config extends { url: string }>({
  config,
  health,
  projection,
  retryConnection,
  connectToLaunched,
  launchDaemon,
  connectTo,
  showRemoteForm,
  setShowRemoteForm,
}: ConnectionRecoveryOptions<Config> & { showRemoteForm: boolean; setShowRemoteForm: (open: boolean) => void }) {
  const recovery =
    projection && health === null
      ? {
          variant: projection.recoveryVariant ?? ("local-unavailable" as const),
          hostUrl: config?.url,
          onRetry: retryConnection,
          onRestarted: connectToLaunched,
          detail: projection.detail,
          showRemoteForm,
          onEnterLocalSetup: () => void launchDaemon(),
          onChooseRemote: () => setShowRemoteForm(true),
          onCloseRemoteForm: () => setShowRemoteForm(false),
          onSwitchToLocalFromRemote: () => {
            setShowRemoteForm(false);
            void launchDaemon();
          },
          onSubmitRemote: (url: string) => {
            setShowRemoteForm(false);
            connectTo({ url, token: "" });
          },
        }
      : null;
  return { engineReady: Boolean(config && health), recovery };
}

/** `connectionRecovery` with the remote form's open state kept for the shell. */
export function useConnectionRecovery<Config extends { url: string }>(options: ConnectionRecoveryOptions<Config>) {
  const [showRemoteForm, setShowRemoteForm] = useState(false);
  return connectionRecovery({ ...options, showRemoteForm, setShowRemoteForm });
}

/**
 * What the recovery view shows for a variant: a server address only for a remote one, and Retry and the local way out
 * only when the variant allows them and the host can act on them.
 */
export function recoveryView({
  variant,
  hostLabel,
  hostUrl,
  hasRetry,
  localAvailable,
}: {
  variant: RecoveryVariant;
  hostLabel?: string;
  hostUrl?: string;
  hasRetry: boolean;
  localAvailable: boolean;
}) {
  const config = getRecoveryConfig(variant, hostLabel, hostUrl);
  return {
    config,
    serverAddress: config.iconKey === "remote" ? formatRecoveryHost(hostLabel, hostUrl) : undefined,
    offersRetry: config.showRetry && hasRetry,
    offersLocal: config.showUseLocal && localAvailable,
  };
}

/** Where the remote form's two ways out lead: a host that gives no dedicated handler gets the older one. */
export function remoteFormExits({
  onCloseRemoteForm,
  onChooseRemote,
  onSwitchToLocalFromRemote,
  onEnterLocalSetup,
}: {
  onCloseRemoteForm?: () => void;
  onChooseRemote?: () => void;
  onSwitchToLocalFromRemote?: () => void;
  onEnterLocalSetup?: () => void;
}) {
  return { back: onCloseRemoteForm ?? onChooseRemote, useLocal: onSwitchToLocalFromRemote ?? onEnterLocalSetup };
}

/** Retry, local restart and remote-form behaviour of a connection recovery screen. */
export function useRecoveryScreen<Config>({
  variant,
  showRemoteForm,
  detail,
  isRetrying,
  onRetry,
  onChooseRemote,
  onCloseRemoteForm,
  onSwitchToLocalFromRemote,
  onEnterLocalSetup,
  onSubmitRemote,
  onRestarted,
  canRestart,
  restart,
}: UseRecoveryScreenOptions<Config>) {
  const [remoteUrl, setRemoteUrl] = useState("");
  const [remoteLabel, setRemoteLabel] = useState("");
  const [restarting, setRestarting] = useState(false);
  const [restartError, setRestartError] = useState<string | null>(null);
  const shownDetail = (restartError ?? detail)?.trim();
  const busy = isRetrying || restarting;

  const restartLocal = useCallback(async () => {
    setRestartError(null);
    if (canRestart()) {
      setRestarting(true);
      try {
        const next = await restart();
        onRestarted?.(next);
      } catch (error) {
        setRestartError(projectConnectionError(error, "local").detail);
      } finally {
        setRestarting(false);
      }
      return;
    }
    onRetry?.();
  }, [canRestart, restart, onRetry, onRestarted]);

  const handleRetry = useCallback(async () => {
    if (variant !== "local-unavailable") {
      onRetry?.();
      return;
    }
    await restartLocal();
  }, [onRetry, restartLocal, variant]);

  const handleLocal = useCallback(async () => {
    const step = resolveRecoveryNextStep(variant, "use-local");
    if (step.kind === "local-setup") {
      onEnterLocalSetup?.();
      return;
    }
    if (onSwitchToLocalFromRemote) {
      onSwitchToLocalFromRemote();
      return;
    }
    await restartLocal();
  }, [onEnterLocalSetup, onSwitchToLocalFromRemote, restartLocal, variant]);

  const handleRemote = useCallback(() => {
    const step = resolveRecoveryNextStep(variant, "use-remote");
    if (step.kind === "remote-form") onChooseRemote?.();
  }, [onChooseRemote, variant]);

  const submitRemote = useCallback(
    (event: FormEvent<HTMLFormElement>) => {
      event.preventDefault();
      if (remoteUrl.trim()) onSubmitRemote?.(remoteUrl.trim(), remoteLabel.trim());
    },
    [onSubmitRemote, remoteLabel, remoteUrl],
  );

  const remoteUrlInputRef = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (showRemoteForm) remoteUrlInputRef.current?.focus();
  }, [showRemoteForm]);

  return {
    remoteFormExits: remoteFormExits({ onCloseRemoteForm, onChooseRemote, onSwitchToLocalFromRemote, onEnterLocalSetup }),
    remoteUrl,
    setRemoteUrl,
    remoteLabel,
    setRemoteLabel,
    restartError,
    shownDetail,
    busy,
    handleRetry,
    handleLocal,
    handleRemote,
    submitRemote,
    canSubmitRemote: Boolean(remoteUrl.trim()),
    remoteUrlInputRef,
  };
}
