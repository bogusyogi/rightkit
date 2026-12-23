export function scoreColor(v: number): string {
  if (v >= 0.85) return "var(--color-accent-2)"; // green — strong
  if (v >= 0.6) return "var(--color-warning)"; // amber — fair
  return "var(--color-text-3)"; // muted — weak
}

export type PanelLook = {
  track: string;
  dimensionLabel: string;
  dimensionValue: string;
  empty: string;
  emptyTag: string;
  emptyTitle: string;
  emptyBody: string;
  tasteCard: string;
  tasteSamples: string;
  tasteFooter: string;
  metricsCard: string;
  metricsCount: string;
};

export const presentPanelLook: PanelLook = {
  track: "h-1.5 w-full rounded-full bg-panel-2 overflow-hidden",
  dimensionLabel: "text-[10px] uppercase tracking-wider text-text-3",
  dimensionValue: "text-[11px] font-mono tabular-nums text-text-2",
  empty: "flex flex-col gap-2 m-auto text-center max-w-[420px] py-12",
  emptyTag: "text-[11px] uppercase text-text-3 font-semibold",
  emptyTitle: "text-[20px] font-bold text-text",
  emptyBody: "text-[13px] text-text-2 leading-relaxed",
  tasteCard: "rounded-xl border border-line bg-panel p-4 flex flex-col gap-3",
  tasteSamples: "text-[11px] text-text-3",
  tasteFooter: "flex items-center gap-2 pt-1 text-[11px]",
  metricsCard: "rounded-xl border border-line bg-panel p-4 flex flex-col gap-2",
  metricsCount: "text-[11px] text-text-3",
};

export function ScoreBar({
  value,
  color,
  trackClassName = presentPanelLook.track,
}: {
  value: number;
  color?: string;
  trackClassName?: string;
}) {
  const pct = Math.max(0, Math.min(1, value)) * 100;
  return (
    <div className={trackClassName}>
      <div
        className="h-full w-full origin-left rounded-full transition-transform"
        style={{ transform: `scaleX(${pct / 100})`, background: color ?? scoreColor(value) }}
      />
    </div>
  );
}

export function Dimension({ label, value, look }: { label: string; value: number; look?: Partial<PanelLook> }) {
  const l = { ...presentPanelLook, ...look };
  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center justify-between">
        <span className={l.dimensionLabel}>{label}</span>
        <span className={l.dimensionValue}>{value.toFixed(2)}</span>
      </div>
      <ScoreBar value={value} trackClassName={l.track} />
    </div>
  );
}

export function RuntimeEmpty({ title, body, look }: { title: string; body: string; look?: Partial<PanelLook> }) {
  const l = { ...presentPanelLook, ...look };
  return (
    <div className={l.empty}>
      <p className={l.emptyTag}>Empty</p>
      <h2 className={l.emptyTitle}>{title}</h2>
      <p className={l.emptyBody}>{body}</p>
    </div>
  );
}

export const panelWrap = "flex-1 min-h-0 overflow-y-auto p-5 flex flex-col gap-3";

export function formatPanelTime(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString();
}
