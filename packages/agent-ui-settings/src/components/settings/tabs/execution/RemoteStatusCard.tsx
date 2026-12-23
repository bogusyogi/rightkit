import { diagnosticsCardStatusClass } from "../shared.js";
import type { RemoteStatusCardProps } from "./types.js";
import type { DiagnosticsStatus } from "@rightkit/agent-ui-core/lib/types";

export function RemoteStatusCard({ title, value, status, detail, className = "rounded-lg", statusClass = diagnosticsCardStatusClass }: RemoteStatusCardProps & { className?: string; statusClass?: (status: DiagnosticsStatus) => string }) {
  return (
    <div
      className={`flex flex-col gap-1 ${className} border px-3 py-2 ${statusClass(status)}`}
    >
      <span className="text-[11px] uppercase text-text-3">{title}</span>
      <strong className="text-[14px] font-semibold text-text">{value}</strong>
      {detail ? <span className="text-[12px] text-text-3 break-all">{detail}</span> : null}
    </div>
  );
}
