import { Badge, Notice } from "@rightkit/react-shell/react";
import { bytes, type DriveCard, type HealthAlert, type HealthReading } from "../api.js";
import { healthSeries, isWarning, lacksMetrics } from "../healthReadings.js";
import { dateLocale, useSystemLabels, type SystemLabels } from "../labels.js";

const day = (secs: number) =>
  new Date(secs * 1000).toLocaleDateString(dateLocale(), { month: "short", day: "numeric", year: "numeric" });
const celsius = (value: number | null) => (value == null ? null : `${Math.round(value)} °C`);

function readingParts(reading: HealthReading, t: SystemLabels): string[] {
  return [
    celsius(reading.temperature_c),
    reading.wear_percent == null ? null : t.driveHealth.wornPercent(reading.wear_percent),
    reading.written_bytes == null ? null : t.driveHealth.writtenBytes(bytes(reading.written_bytes)),
  ].filter((part): part is string => part !== null);
}

export function DriveHealthLine({ card, toolAvailable }: { card: DriveCard | undefined; toolAvailable: boolean }) {
  const t = useSystemLabels();
  if (!card) return null;
  if (!card.disk) return <span className="health-line muted small">{t.driveHealth.healthNotRead}</span>;
  if (card.status === "unknown") {
    return (
      <span className="health-line muted small">
        {toolAvailable ? t.driveHealth.notReadYet : t.driveHealth.installSmartmontools}
      </span>
    );
  }
  if (card.status === "unavailable") {
    return (
      <span className="health-line small">
        <span className="muted">{t.driveHealth.unavailableConnection}</span>
        {card.latest && (
          <span className="muted">
            {t.driveHealth.lastReading(day(card.latest.at), readingParts(card.latest, t).join(" · "))}
          </span>
        )}
      </span>
    );
  }
  if (!card.latest) return null;
  const warning = card.status === "warning";
  return (
    <span className="health-line small">
      <Badge tone={warning ? "warn" : "ok"}>{warning ? t.driveHealth.warning : t.driveHealth.ok}</Badge>
      {readingParts(card.latest, t).map((part) => (
        <span key={part} className="muted">
          {part}
        </span>
      ))}
      {lacksMetrics(card.latest) && <span className="muted">{t.driveHealth.needsAdmin}</span>}
    </span>
  );
}

function Metric({ label, value }: { label: string; value: string }) {
  return (
    <div className="health-metric">
      <span className="muted small">{label}</span>
      <span className="strong">{value}</span>
    </div>
  );
}

function Sparkline({ label, unit, points }: { label: string; unit: string; points: { at: number; value: number }[] }) {
  const t = useSystemLabels();
  if (points.length === 0) return null;
  const last = points[points.length - 1];
  const values = points.map((p) => p.value);
  const low = Math.min(...values);
  const high = Math.max(...values);
  const first = points[0].at;
  const span = high - low || 1;
  const width = 260;
  const height = 44;
  const x = (at: number) => {
    const range = last.at - first;
    return range === 0 ? width / 2 : 2 + ((at - first) / range) * (width - 4);
  };
  const y = (value: number) => height - 4 - ((value - low) / span) * (height - 8);
  const path = points.map((p, i) => `${i === 0 ? "M" : "L"}${x(p.at).toFixed(1)},${y(p.value).toFixed(1)}`).join(" ");
  return (
    <div className="health-spark">
      <div className="small">
        <span className="muted">{label}</span> <span className="strong">{last.value}{unit}</span>{" "}
        <span className="muted">
          {low}–{high}
          {unit} · {day(first)}
          {first !== last.at ? ` – ${day(last.at)}` : ""}
        </span>
      </div>
      {points.length < 2 ? (
        <span className="muted small">{t.driveHealth.oneReading}</span>
      ) : (
        <svg viewBox={`0 0 ${width} ${height}`} preserveAspectRatio="none" role="img" aria-label={t.driveHealth.overTime(label)}>
          <path d={path} fill="none" stroke="var(--rk-accent)" strokeWidth={1.5} vectorEffect="non-scaling-stroke" />
        </svg>
      )}
    </div>
  );
}

export function DriveHealthPanel({
  card,
  alerts,
  toolAvailable,
}: {
  card: DriveCard | undefined;
  alerts: HealthAlert[];
  toolAvailable: boolean;
}) {
  const t = useSystemLabels();
  if (!card) return null;
  const latest = card.latest;
  const ownAlerts = alerts.filter((alert) => alert.disk === card.disk);
  return (
    <section className="card-block health-panel" aria-label={t.driveHealth.driveHealthLabel}>
      <div className="block-head">
        <span className="strong">{card.model ?? card.disk ?? t.driveHealth.driveFallback}</span>
        <span className="muted small">{card.mount}</span>
      </div>
      {!card.disk && <div className="muted small">{t.driveHealth.couldNotMatch}</div>}
      {card.disk && !toolAvailable && <div className="muted small">{t.driveHealth.installSmartmontools}.</div>}
      {card.status === "unavailable" && (
        <Notice className="small" action={latest ? <span className="muted">{t.driveHealth.lastGoodReading}: {day(latest.at)}</span> : undefined}>
          {t.driveHealth.unavailableNotice}
        </Notice>
      )}
      {latest && lacksMetrics(latest) && <div className="muted small">{t.driveHealth.needsAdmin}.</div>}
      {latest && (
        <div className="health-grid">
          <Metric label={t.driveHealth.health} value={isWarning(latest) ? t.driveHealth.warning : t.driveHealth.ok} />
          <Metric label={t.driveHealth.temperature} value={celsius(latest.temperature_c) ?? "—"} />
          <Metric label={t.driveHealth.wear} value={latest.wear_percent == null ? "—" : `${latest.wear_percent}%`} />
          <Metric label={t.driveHealth.written} value={latest.written_bytes == null ? "—" : bytes(latest.written_bytes)} />
          <Metric label={t.driveHealth.powerOnTime} value={latest.power_on_hours == null ? "—" : `${latest.power_on_hours.toLocaleString()} h`} />
          <Metric label={t.driveHealth.criticalWarnings} value={latest.critical_warning == null ? "—" : String(latest.critical_warning)} />
          <Metric label={t.driveHealth.mediaErrors} value={latest.media_errors == null ? "—" : String(latest.media_errors)} />
        </div>
      )}
      {latest && (
        <div className="health-section">
          <span className="muted small">{t.driveHealth.selfTests}</span>
          {latest.self_tests.length === 0 && <span className="muted small">{t.driveHealth.noSelfTests}</span>}
          {latest.self_tests.map((test, index) => (
            <div key={`${test.kind}-${index}`} className="health-test small">
              <span>{test.kind}</span>
              <span className="muted">
                {test.result}
                {test.power_on_hours != null ? t.driveHealth.atHours(test.power_on_hours.toLocaleString()) : ""}
              </span>
            </div>
          ))}
        </div>
      )}
      <Sparkline label={t.driveHealth.temperature} unit=" °C" points={healthSeries(card.history, (r) => r.temperature_c)} />
      <Sparkline label={t.driveHealth.wear} unit="%" points={healthSeries(card.history, (r) => r.wear_percent)} />
      <div className="health-section">
        <span className="muted small">{t.driveHealth.alerts}</span>
        {ownAlerts.length === 0 && <span className="muted small">{t.driveHealth.noAlerts}</span>}
        {ownAlerts.slice(0, 10).map((alert) => (
          <span key={alert.id} className="small">
            {day(alert.at)} · {alert.message}
          </span>
        ))}
      </div>
    </section>
  );
}
