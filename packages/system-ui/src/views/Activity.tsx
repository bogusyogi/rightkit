import { useMemo, useState } from "react";
import { Button, Select } from "@rightkit/react-shell/react";
import { bytes, isWindows, type ActivityRow, type ActivityTotal } from "../api.js";
import { activityRowKey, useActivityTimeline } from "../activityTimeline.js";
import { dateLocale, useSystemLabels, type SystemLabels } from "../labels.js";

const KIND_ORDER: ActivityRow["kind"][] = ["Cleanup", "Undo", "Uninstall", "App update", "Drive health", "Scan", "Send", "Chat", "Remote", "File index", "Hub"];

const startOfDay = (date: Date) => new Date(date.getFullYear(), date.getMonth(), date.getDate());

function dayLabel(at: number, now: Date, t: SystemLabels): string {
  const day = startOfDay(new Date(at * 1000));
  const today = startOfDay(now);
  const yesterday = new Date(today);
  yesterday.setDate(today.getDate() - 1);
  if (day.getTime() === today.getTime()) return t.activity.today;
  if (day.getTime() === yesterday.getTime()) return t.activity.yesterday;
  return day.toLocaleDateString(dateLocale(), { weekday: "short", month: "short", day: "numeric", year: "numeric" });
}

const clock = (at: number) => new Date(at * 1000).toLocaleTimeString(dateLocale(), { hour: "numeric", minute: "2-digit" });

function sectionTitle(section: string, t: SystemLabels): string {
  switch (section) {
    case "cleanup":
      return t.activity.sectionCleanup;
    case "apps":
      return t.activity.sectionApps;
    case "storage":
      return t.activity.sectionStorage;
    case "chat":
      return t.activity.sectionChat;
    default:
      return section;
  }
}

function totalTitle(period: ActivityTotal["period"], t: SystemLabels): string {
  return period === "week" ? t.activity.thisWeek : t.activity.thisMonth;
}

export function Activity({ onNavigate }: { onNavigate: (section: string) => void }) {
  const t = useSystemLabels();
  const { rows, unreadable, totals, more, busy, error, loadOlder } = useActivityTimeline();
  const [filter, setFilter] = useState("All");
  const kinds = useMemo(() => KIND_ORDER.filter((kind) => (rows ?? []).some((row) => row.kind === kind)), [rows]);
  const current = kinds.includes(filter as ActivityRow["kind"]) ? filter : "All";
  const visible = useMemo(
    () => (rows ?? []).filter((row) => current === "All" || row.kind === current),
    [rows, current],
  );
  const trash = isWindows ? t.activity.recycleBin : t.activity.trash;
  const utc = (at: number) => t.activity.utcStamp(new Date(at * 1000).toISOString().slice(0, 16).replace("T", " "));

  const now = new Date();
  const groups: { label: string; rows: NonNullable<typeof rows> }[] = [];
  for (const row of visible) {
    const label = dayLabel(row.at, now, t);
    const last = groups[groups.length - 1];
    if (last && last.label === label) last.rows.push(row);
    else groups.push({ label, rows: [row] });
  }

  return (
    <div className="ck-activity">
      <div className="ck-activity-head">
        <p className="muted">{t.activity.subtitle}</p>
        <Select
          className="ck-activity-select"
          label={t.activity.filterByKind}
          value={current}
          disabled={rows === null}
          onChange={setFilter}
          options={[{ value: "All", label: t.activity.allKinds }, ...kinds.map((kind) => ({ value: kind, label: kind }))]}
        />
      </div>

      {error && <p className="ck-activity-error" role="alert">{t.activity.loadFailed}{error}</p>}

      {rows === null && !error && <p className="muted">{t.activity.loading}</p>}

      {rows !== null && rows.length === 0 && (
        <div className="ck-activity-empty">
          <strong>{t.activity.emptyTitle}</strong>
          <p className="muted">{t.activity.emptyBody}</p>
        </div>
      )}

      {rows !== null && rows.length > 0 && visible.length === 0 && (
        <p className="muted">{t.activity.noKindRecords(current.toLowerCase())}</p>
      )}

      {totals.length > 0 && current === "All" && (
        <section className="ck-activity-day" aria-label={t.activity.totals}>
          <h2>{t.activity.totals}</h2>
          <ul className="ck-activity-list">
            {totals.map((total) => (
              <li key={total.period} className="ck-activity-row">
                <span className="ck-activity-kind">{totalTitle(total.period, t)}</span>
                <span className="ck-activity-summary">
                  {total.events} {total.events === 1 ? t.activity.record : t.activity.records}, {total.transfers} {total.transfers === 1 ? t.activity.transfer : t.activity.transfers},{" "}
                  {bytes(total.moved_bytes)} {t.activity.movedToTrash(trash)} {t.activity.range(utc(total.from), utc(total.to))}
                </span>
              </li>
            ))}
          </ul>
          <p className="muted ck-activity-note">{t.activity.totalsNote}</p>
        </section>
      )}

      {groups.map((group) => (
        <section key={group.label} className="ck-activity-day" aria-label={group.label}>
          <h2>{group.label}</h2>
          <ul className="ck-activity-list">
            {group.rows.map((row) => (
              <li key={activityRowKey(row)} className="ck-activity-row">
                <time className="ck-activity-time" dateTime={new Date(row.at * 1000).toISOString()}>{clock(row.at)}</time>
                <span className="ck-activity-kind">{row.kind}</span>
                <span className="ck-activity-summary">{row.summary}</span>
                {row.open && (
                  <Button size="sm" variant="secondary" onClick={() => onNavigate(row.open as string)}>
                    {t.activity.openSection(sectionTitle(row.open, t))}
                  </Button>
                )}
              </li>
            ))}
          </ul>
        </section>
      ))}

      {more && (
        <div className="ck-activity-more">
          <Button size="sm" variant="secondary" onClick={() => void loadOlder()} disabled={busy}>
            {t.activity.loadOlder}
          </Button>
        </div>
      )}

      {unreadable.length > 0 && (
        <p className="muted ck-activity-note">{t.activity.couldNotRead(unreadable.join(", "))}</p>
      )}
    </div>
  );
}
