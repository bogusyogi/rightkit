import { bytes, type ChromeSnapshots } from "../api.js";
import { dateLocale, useSystemLabels } from "../labels.js";

const dateText = (secs: number) => new Date(secs * 1000).toLocaleDateString(dateLocale(), { month: "short", day: "numeric" });

export function ChromeSnapshotsLine({ info }: { info: ChromeSnapshots | null | undefined }) {
  const t = useSystemLabels();
  if (!info || info.count === 0) return null;
  const n = info.count;
  const delta = info.since_at != null && info.since_count != null ? n - info.since_count : null;
  const since = info.since_at != null ? dateText(info.since_at) : "";
  const change = delta == null || delta === 0 ? null : delta < 0 ? t.chromeSnapshots.fewerSince(-delta, since) : t.chromeSnapshots.moreSince(delta, since);
  const detail = !info.reclaimable_known
    ? t.chromeSnapshots.apparentMuchLess(bytes(info.apparent_bytes))
    : info.reclaimable_bytes === 0
      ? t.chromeSnapshots.nothingToFree
      : t.chromeSnapshots.aboutToGain(bytes(info.reclaimable_bytes), bytes(info.apparent_bytes));
  return (
    <div className="finding" title={t.chromeSnapshots.tooltip}>
      <span />
      <div className="finding-main">
        <span className="name">
          {n === 1 ? t.chromeSnapshots.snapshotOne : t.chromeSnapshots.snapshotMany}
          <span className="muted"> · {n}{change ? ` (${change})` : ""}</span>
        </span>
        <span className="muted small finding-reason">
          {detail}
          {info.running && ` · ${t.chromeSnapshots.closeChromeToClear(n === 1 ? t.chromeSnapshots.it : t.chromeSnapshots.them)}`}
        </span>
      </div>
      <span className="size strong">{info.reclaimable_known ? bytes(info.reclaimable_bytes) : ""}</span>
      <span />
    </div>
  );
}
