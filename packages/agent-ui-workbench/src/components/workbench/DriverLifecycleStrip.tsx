import type { DaemonConfig, ExternalDriverKind } from "@rightkit/agent-ui-core/lib/types";
import { useDriverLifecycleStrip, type Tone } from "./useDriverLifecycleStrip.js";

function statusToneClass(tone: Tone) {
  switch (tone) {
    case "ready":
      return "bg-success";
    case "active":
      return "bg-accent";
    case "attention":
      return "bg-warning";
    case "failed":
      return "bg-danger";
    default:
      return "bg-text-3/50";
  }
}

export default function DriverLifecycleStrip({
  config,
  sessionId,
  driverKind,
  onManage,
}: {
  config: DaemonConfig | null;
  sessionId: string;
  driverKind: ExternalDriverKind;
  onManage: () => void;
}) {
  const {
    lifecycle,
    recoveryReason,
    refreshing,
    refresh,
    label,
    tone,
    detail,
    primaryActionLabel,
    primaryAction,
    showRetry,
    driverLabel,
    metadata,
  } = useDriverLifecycleStrip({ config, sessionId, driverKind, onManage });

  return (
    <section
      data-testid="driver-lifecycle-strip"
      data-driver-kind={driverKind}
      data-driver-lifecycle={lifecycle}
      data-driver-recovery={recoveryReason ?? undefined}
      className="mb-1 flex items-center gap-2 rounded-lg border border-line bg-panel px-3 py-2"
      aria-label={`${driverLabel} conductor status`}
    >
      <span
        className={`h-2 w-2 shrink-0 rounded-full ${statusToneClass(tone)}`}
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">
        <div className="flex min-w-0 items-center gap-2 text-[12px]">
          <span className="font-semibold text-text">{driverLabel}</span>
          <span className="text-text-2">{label}</span>
          {metadata ? <span className="truncate text-[10px] text-text-3">{metadata}</span> : null}
        </div>
        <p className="truncate text-[10px] leading-4 text-text-3" title={detail}>
          {detail}
        </p>
      </div>
      {recoveryReason ? (
        <button
          type="button"
          className="cr-control-pill shrink-0 px-2 py-1 text-[11px]"
          disabled={recoveryReason === "lease_expired" && refreshing}
          onClick={primaryAction}
        >
          {recoveryReason === "lease_expired" && refreshing ? "Reconnecting…" : primaryActionLabel}
        </button>
      ) : (
        <>
          {showRetry ? (
            <button
              type="button"
              className="cr-control-pill shrink-0 px-2 py-1 text-[11px]"
              disabled={refreshing}
              onClick={() => void refresh()}
            >
              {refreshing ? "Retrying…" : "Retry"}
            </button>
          ) : null}
          <button
            type="button"
            className="cr-control-pill shrink-0 px-2 py-1 text-[11px]"
            onClick={onManage}
          >
            Manage
          </button>
        </>
      )}
    </section>
  );
}
