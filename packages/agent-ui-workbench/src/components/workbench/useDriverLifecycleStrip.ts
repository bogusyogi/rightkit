import { useMemo } from "react";
import type { DriverRecoveryReason } from "@rightkit/agent-ui-core/lib/daemon/drivers";
import type {
  DaemonConfig,
  DriverBindingStatus,
  DriverLifecycle,
  ExternalDriverKind,
} from "@rightkit/agent-ui-core/lib/types";
import { hostAppName } from "../../appName.js";
import { useDriverLifecycle } from "./useDriverLifecycle.js";

export type Tone = "ready" | "active" | "attention" | "failed" | "idle";

/** A recovery action stands in for both Retry and Manage. */
export function driverStripButtons(recoveryReason: DriverRecoveryReason | null | undefined, showRetry: boolean) {
  const recovering = Boolean(recoveryReason);
  return { recovery: recovering, retry: !recovering && showRetry, manage: !recovering };
}

const lifecyclePresentation: Record<
  DriverLifecycle | "waiting_for_child" | "not_started" | "status_unavailable",
  { label: string; tone: Tone; detail: string }
> = {
  unavailable: {
    label: "Unavailable",
    tone: "failed",
    detail: "Driver is not installed or could not be discovered.",
  },
  authentication_required: {
    label: "Login required",
    tone: "attention",
    detail: "Authenticate this driver before starting work.",
  },
  leased: {
    label: "Starting",
    tone: "active",
    detail: "Governed capabilities are ready for this session.",
  },
  starting: {
    label: "Starting",
    tone: "active",
    detail: "Driver process is connecting.",
  },
  ready: {
    label: "Ready",
    tone: "ready",
    detail: "Driver is connected and ready.",
  },
  running: {
    label: "Active",
    tone: "active",
    get detail() {
      return `Driver is working through ${hostAppName()}.`;
    },
  },
  waiting_for_approval: {
    label: "Waiting for approval",
    tone: "attention",
    detail: "Review the pending governed action in this session.",
  },
  waiting_for_child: {
    label: "Waiting for child",
    tone: "active",
    detail: "Driver is waiting for a delegated agent.",
  },
  interrupted: {
    label: "Interrupted",
    tone: "attention",
    detail: "Driver stopped mid-turn and can be resumed.",
  },
  completed: {
    label: "Completed",
    tone: "ready",
    detail: "Driver finished this turn.",
  },
  recovery_required: {
    label: "Recovery required",
    tone: "attention",
    detail: "Review the durable claim, then restart or resume this driver.",
  },
  failed: {
    label: "Failed",
    tone: "failed",
    detail: "Driver needs attention before work can continue.",
  },
  stopped: {
    label: "Stopped",
    tone: "idle",
    detail: "Driver is not running.",
  },
  not_started: {
    label: "Ready to start",
    tone: "idle",
    detail: "Send a message and this session's driver starts automatically.",
  },
  status_unavailable: {
    label: "Status unavailable",
    tone: "failed",
    detail: "Driver status could not be loaded.",
  },
};

const recoveryPresentation: Record<
  DriverRecoveryReason,
  { label: string; tone: Tone; actionLabel: string }
> = {
  lost_process: {
    label: "Driver lost",
    tone: "attention",
    actionLabel: "Restart driver",
  },
  unsupported_schema: {
    label: "Unsupported driver version",
    tone: "attention",
    actionLabel: "Open conductor settings",
  },
  lease_expired: {
    label: "Driver access expired",
    tone: "attention",
    actionLabel: "Reconnect",
  },
};

function recoveryDetail(
  reason: DriverRecoveryReason,
  binding: DriverBindingStatus | null,
  error: string | null,
) {
  switch (reason) {
    case "lost_process":
      return (
        binding?.diagnostic ??
        "A prior driver process stopped after claiming work. Review the durable claim before restarting."
      );
    case "unsupported_schema":
      return `This driver reports protocol "${binding?.version.protocolVersion ?? "unknown"}", which ${hostAppName()} doesn't support yet.`;
    case "lease_expired":
      return error ?? "This session's driver access expired.";
  }
}

const defaultDriverLabels: Record<string, string> = {
  claude: "Claude",
  codex: "Codex",
  grok: "Grok Build",
  cursor: "Cursor Agent",
  cline: "Cline",
  commandcode: "Command Code",
};

export function useDriverLifecycleStrip({
  config,
  sessionId,
  driverKind,
  onManage,
  driverLabels = defaultDriverLabels,
}: {
  config: DaemonConfig | null;
  sessionId: string;
  driverKind: ExternalDriverKind;
  onManage: () => void;
  driverLabels?: Record<string, string>;
}) {
  const {
    binding,
    error,
    refreshing,
    refresh,
    recoveryReason,
    reconnecting,
    resumed,
    lifecycle,
  } = useDriverLifecycle({ config, sessionId, driverKind });

  let label: string;
  let tone: Tone;
  let detail: string;
  let primaryActionLabel = "Manage";
  let primaryAction = onManage;
  const showRetry = Boolean(error) && !recoveryReason;

  if (recoveryReason) {
    const info = recoveryPresentation[recoveryReason];
    label = info.label;
    tone = info.tone;
    detail = recoveryDetail(recoveryReason, binding, error);
    primaryActionLabel = info.actionLabel;
    primaryAction = recoveryReason === "lease_expired" ? () => void refresh() : onManage;
  } else if (reconnecting) {
    label = "Reconnecting";
    tone = "attention";
    detail = "Re-establishing the existing driver session.";
  } else if (resumed) {
    label = "Resumed";
    tone = "ready";
    detail = "The driver picked back up from where it left off.";
  } else {
    const presentation = lifecyclePresentation[lifecycle];
    const diagnostic = error ?? binding?.diagnostic ?? null;
    const gatewayFailure =
      binding?.gatewayState.state === "failed" ? binding.gatewayState.message : null;
    label = presentation.label;
    tone = presentation.tone;
    detail = gatewayFailure ?? diagnostic ?? presentation.detail;
  }

  const driverLabel = driverLabels[driverKind] ?? driverKind;
  const version = binding?.version.binaryVersion;
  const metadata = useMemo(
    () =>
      [version, binding?.gatewayState.state === "ready" ? "gateway connected" : null]
        .filter(Boolean)
        .join(" · "),
    [binding?.gatewayState.state, version],
  );

  return {
    lifecycle,
    recoveryReason,
    refreshing,
    leaseReconnecting: recoveryReason === "lease_expired" && refreshing,
    refresh,
    label,
    tone,
    detail,
    primaryActionLabel,
    primaryAction,
    buttons: driverStripButtons(recoveryReason, showRetry),
    driverLabel,
    metadata,
  };
}
