export default function RuntimeStat({
  label,
  value,
  containerClassName = "rounded-lg border border-line bg-panel px-3 py-2",
  labelClassName = "text-[10px] font-semibold uppercase text-text-3",
}: {
  label: string;
  value: number | string;
  containerClassName?: string;
  labelClassName?: string;
}) {
  return (
    <div className={containerClassName}>
      <div className={labelClassName}>{label}</div>
      <div className="mt-1 font-mono text-[18px] font-semibold tabular-nums text-text">{value}</div>
    </div>
  );
}
