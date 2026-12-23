import type { DispatchDecision } from "@rightkit/agent-ui-core/lib/types";

const defaultClassNames = {
  badge: "inline-flex h-6 items-center rounded-md border px-2 text-[11px] font-medium",
  multiAgent: "border-line-2 bg-panel-2 text-text",
  direct: "border-line bg-panel text-text-2",
};

export function DispatchBadge({
  decision,
  classNames,
}: {
  decision: DispatchDecision | null;
  classNames?: Partial<typeof defaultClassNames>;
}) {
  const look = { ...defaultClassNames, ...classNames };
  if (!decision) return null;

  // Dispatch strategy is metadata, not a pass/fail status — brand.md reserves
  // the accent color for interactive/current elements, never a status label.
  // Distinguish "multi-agent" from "direct" by weight, not color.
  const label = decision.strategy === "multi-agent" ? "multi-agent" : "direct";
  const tone =
    label === "multi-agent"
      ? look.multiAgent
      : look.direct;

  return (
    <span
      className={`${look.badge} ${tone}`}
      title={decision.rationale}
    >
      {label}
    </span>
  );
}
