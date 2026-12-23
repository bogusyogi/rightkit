import { Button } from "@rightkit/react-shell/react";
import { useEffect, useMemo, useRef } from "react";
import { hhmm } from "../lib/calendarUtils.js";
import { FIRST_VISIBLE_HOUR, HOURS, monthGridCells, slotAt, timeGridColumns } from "../lib/calendarLayout.js";
import { useViewLabels } from "./viewLabels.js";
import type { CalEvent } from "../client.js";

export function MonthGrid({ cursor, events, today, onDay, onEvent }: {
  cursor: number; events: CalEvent[]; today: number; onDay: (ms: number) => void; onEvent: (e: CalEvent) => void;
}) {
  const labels = useViewLabels();
  const cells = useMemo(() => monthGridCells(cursor, events, today), [cursor, events, today]);
  return (
    <div className="month-grid">
      <div className="month-dow">
        {labels.calendarWeekdays.map((w) => <div key={w} className="dow-cell">{w}</div>)}
      </div>
      <div className="month-cells">
        {cells.map(({ ms, date: day, inMonth, isToday, events: dayEvents }, i) => (
          <div
            key={i}
            className={`month-cell ${inMonth ? "" : "out"} ${isToday ? "today" : ""}`}
            onClick={() => onDay(ms)}
          >
            <Button variant="ghost" className="hit-overlay" aria-label={day.toDateString()} />
            <div className="month-daynum">
              <span className={isToday ? "today-pill" : ""}>{day.getDate()}</span>
            </div>
            <div className="month-events">
              {dayEvents.slice(0, 4).map((e) => (
                <Button variant="ghost"
                  key={e.id}
                  className={`cal-chip ${e.all_day ? "allday" : ""}`}
                  title={e.summary}
                  onClick={(ev) => { ev.stopPropagation(); onEvent(e); }}
                >
                  {!e.all_day && <span className="chip-dot" />}
                  {!e.all_day && <span className="chip-time">{hhmm(e.start)}</span>}
                  <span className="chip-name">{e.summary || labels.calendarUntitled}</span>
                </Button>
              ))}
              {dayEvents.length > 4 && <span className="chip-more">{labels.calendarMoreEvents(dayEvents.length - 4)}</span>}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

const HOUR_PX = 48;

export function TimeGrid({ days, events, today, nowMin, onSlot, onEvent }: {
  days: number[]; events: CalEvent[]; today: number; nowMin: number; onSlot: (ms: number) => void; onEvent: (e: CalEvent) => void;
}) {
  const labels = useViewLabels();
  const columns = timeGridColumns(days, events, today);
  const bodyRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (bodyRef.current) bodyRef.current.scrollTop = FIRST_VISIBLE_HOUR * HOUR_PX;
  }, []);
  const cols = `64px repeat(${days.length}, 1fr)`;
  return (
    <div className="time-grid">
      <div className="tg-head" style={{ gridTemplateColumns: cols }}>
        <div className="tg-corner" />
        {columns.map(({ ms, date, isToday }) => (
          <div key={ms} className={`tg-day-head ${isToday ? "today" : ""}`}>
            <span className="tg-dow">{labels.calendarWeekdays[date.getDay()]}</span>
            <span className={`tg-daynum ${isToday ? "today-pill" : ""}`}>{date.getDate()}</span>
          </div>
        ))}
      </div>
      <div className="tg-allday" style={{ gridTemplateColumns: cols }}>
        <div className="tg-corner tg-allday-label">all-day</div>
        {columns.map(({ ms, allDay }) => (
          <div key={ms} className="tg-allday-col">
            {allDay.map((e) => (
              <Button variant="ghost" key={e.id} className="cal-chip allday" title={e.summary} onClick={() => onEvent(e)}>
                <span className="chip-name">{e.summary || labels.calendarUntitled}</span>
              </Button>
            ))}
          </div>
        ))}
      </div>
      <div className="tg-body" ref={bodyRef} style={{ gridTemplateColumns: cols }}>
        <div className="tg-gutter">
          {HOURS.map((h) => (
            <div key={h} className="tg-hour-label" style={{ height: HOUR_PX }}>
              {h === 0 ? "" : labels.calendarHour(h)}
            </div>
          ))}
        </div>
        {columns.map(({ ms, isToday, timed }) => (
          <div
            key={ms}
            className={`tg-col ${isToday ? "today" : ""}`}
            style={{ height: 24 * HOUR_PX }}
            onClick={(ev) => {
              const rect = (ev.currentTarget as HTMLElement).getBoundingClientRect();
              onSlot(slotAt(ms, ev.clientY - rect.top, HOUR_PX));
            }}
          >
            {HOURS.map((h) => (
              <div key={h} className="tg-hline" style={{ top: h * HOUR_PX }} />
            ))}
            {isToday && <div className="tg-now" style={{ top: (nowMin / 60) * HOUR_PX }} />}
            {timed.map(({ event: e, startMinute, endMinute, lane, lanes }) => {
              const w = 100 / lanes;
              return (
                <Button variant="ghost"
                  key={e.id}
                  className="tg-event"
                  style={{
                    top: (startMinute / 60) * HOUR_PX,
                    height: ((endMinute - startMinute) / 60) * HOUR_PX,
                    left: `calc(${lane * w}% + 2px)`,
                    width: `calc(${w}% - 4px)`,
                  }}
                  title={e.summary}
                  onClick={(ev) => { ev.stopPropagation(); onEvent(e); }}
                >
                  <span className="tg-event-name">{e.summary || labels.calendarUntitled}</span>
                  <span className="tg-event-time">{hhmm(e.start)}{e.meet_link ? ` · ${labels.calendarOnlineMarker}` : ""}</span>
                </Button>
              );
            })}
          </div>
        ))}
      </div>
    </div>
  );
}
