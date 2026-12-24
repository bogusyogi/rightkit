// The arithmetic behind the calendar grids and the event editor: which events fall in which cell, how overlapping
// events share a column, and how the form's fields change. No markup, sizes or colours.
import type { CalEvent, EventForm, EventPatch } from "../client.js";
import type { CalendarLabels } from "../models/labels.js";
import { WEEKDAYS, addDays, eventDay, hhmm, sameDay, startOfWeek } from "./calendarUtils.js";

export interface MonthCell {
  ms: number;
  date: Date;
  inMonth: boolean;
  isToday: boolean;
  /** The day in words, for the control that stands for it. */
  label: string;
  /** Every event of the day; the host decides how many to show. */
  events: CalEvent[];
}

/** The six weeks around `cursor`'s month. */
export function monthGridCells(cursor: number, events: CalEvent[], today: number): MonthCell[] {
  const d = new Date(cursor);
  const first = new Date(d.getFullYear(), d.getMonth(), 1).getTime();
  const gridStart = startOfWeek(first);
  const month = d.getMonth();
  const byDay = new Map<number, CalEvent[]>();
  for (const e of events) {
    const k = eventDay(e);
    (byDay.get(k) ?? byDay.set(k, []).get(k)!).push(e);
  }
  return Array.from({ length: 42 }, (_, i) => {
    const ms = addDays(gridStart, i);
    const date = new Date(ms);
    return { ms, date, inMonth: date.getMonth() === month, isToday: ms === today, label: date.toDateString(), events: byDay.get(ms) ?? [] };
  });
}

/** The days a week or day view shows. */
export function calendarDays(cursor: number, view: "month" | "week" | "day"): number[] {
  if (view === "week") return Array.from({ length: 7 }, (_, i) => addDays(startOfWeek(cursor), i));
  const d = new Date(cursor);
  d.setHours(0, 0, 0, 0);
  return [d.getTime()];
}

const minOf = (iso: string) => {
  const d = new Date(iso);
  return d.getHours() * 60 + d.getMinutes();
};

/** Side-by-side lanes for events that overlap, by event id. */
export function packLanes(evs: CalEvent[]): Map<string, { lane: number; lanes: number }> {
  const res = new Map<string, { lane: number; lanes: number }>();
  const items = evs
    .map((e) => {
      const s = new Date(e.start).getTime();
      const en = e.end ? new Date(e.end).getTime() : s + 3600000;
      return { id: e.id, s, en: Math.max(en, s + 15 * 60000) };
    })
    .sort((a, b) => a.s - b.s);
  let i = 0;
  while (i < items.length) {
    let clusterEnd = items[i].en;
    const cluster = [items[i]];
    let j = i;
    while (j + 1 < items.length && items[j + 1].s < clusterEnd) {
      j++;
      cluster.push(items[j]);
      clusterEnd = Math.max(clusterEnd, items[j].en);
    }
    const laneEnds: number[] = [];
    for (const it of cluster) {
      let lane = laneEnds.findIndex((end) => end <= it.s);
      if (lane === -1) {
        lane = laneEnds.length;
        laneEnds.push(it.en);
      } else laneEnds[lane] = it.en;
      res.set(it.id, { lane, lanes: 0 });
    }
    for (const it of cluster) res.get(it.id)!.lanes = laneEnds.length;
    i = j + 1;
  }
  return res;
}

export interface TimedEvent {
  event: CalEvent;
  /** Minutes after midnight. */
  startMinute: number;
  endMinute: number;
  lane: number;
  lanes: number;
}

export interface TimeColumn {
  ms: number;
  date: Date;
  isToday: boolean;
  allDay: CalEvent[];
  timed: TimedEvent[];
}

/** One column per day, with timed events placed by minute and lane. */
export function timeGridColumns(days: number[], events: CalEvent[], today: number): TimeColumn[] {
  return days.map((ms) => {
    const dayEvents = events
      .filter((e) => !e.all_day && sameDay(eventDay(e), ms))
      .sort((a, b) => new Date(a.start).getTime() - new Date(b.start).getTime());
    const lanes = packLanes(dayEvents);
    return {
      ms,
      date: new Date(ms),
      isToday: ms === today,
      allDay: events.filter((e) => e.all_day && sameDay(eventDay(e), ms)),
      timed: dayEvents.map((event) => {
        const startMinute = minOf(event.start);
        const rawEnd = event.end
          ? minOf(event.end) + (new Date(event.end).getDate() !== new Date(event.start).getDate() ? 1440 : 0)
          : startMinute + 60;
        const li = lanes.get(event.id) ?? { lane: 0, lanes: 1 };
        return { event, startMinute, endMinute: Math.max(startMinute + 20, rawEnd), lane: li.lane, lanes: li.lanes };
      }),
    };
  });
}

/** Where a timed event's lane sits in its column: its left edge and width, both as percentages of the column. */
export function laneGeometry(lane: number, lanes: number): { leftPct: number; widthPct: number } {
  const widthPct = 100 / lanes;
  return { leftPct: lane * widthPct, widthPct };
}

/** How far down a time column, whose hours are `hourHeight` tall, a minute of the day sits. */
export function minuteOffset(minute: number, hourHeight: number): number {
  return (minute / 60) * hourHeight;
}

/** A timed event's top edge and height in such a column. */
export function spanGeometry(startMinute: number, endMinute: number, hourHeight: number): { top: number; height: number } {
  return { top: minuteOffset(startMinute, hourHeight), height: minuteOffset(endMinute - startMinute, hourHeight) };
}

/** The events a month-grid day shows before it says how many more there are. */
export const MONTH_DAY_EVENT_CAP = 4;

/** The events a day shows under `cap`, and how many it hides (0 when it hides none). */
export function dayEventCap(events: CalEvent[], cap: number = MONTH_DAY_EVENT_CAP): { shown: CalEvent[]; more: number } {
  return { shown: events.slice(0, cap), more: Math.max(0, events.length - cap) };
}

export const HOURS: readonly number[] = Array.from({ length: 24 }, (_, h) => h);
/** The hour a time grid scrolls to when it opens. */
export const FIRST_VISIBLE_HOUR = 7;

/** The start time of the hour slot `offsetY` falls in, for a column whose hours are `hourHeight` tall. */
export function slotAt(dayMs: number, offsetY: number, hourHeight: number): number {
  const hour = Math.max(0, Math.min(23, Math.floor(offsetY / hourHeight)));
  return new Date(dayMs).setHours(hour, 0, 0, 0);
}

/** The addresses in the guest field, however they were separated. */
export const splitGuests = (text: string) => text.split(/[,;\s]+/).filter(Boolean);

/** The title an event shows: its summary, or the untitled label when it has none. */
export function eventTitle(ev: CalEvent, labels: CalendarLabels): string {
  return ev.summary || labels.calendarUntitled;
}

/** The time a chip shows: null for an all-day event; otherwise its start, plus the online marker when `withMarker`
 *  is set and the event has a Meet link. */
export function chipTime(ev: CalEvent, labels: CalendarLabels, withMarker = false): string | null {
  if (ev.all_day) return null;
  return hhmm(ev.start) + (withMarker && ev.meet_link ? ` · ${labels.calendarOnlineMarker}` : "");
}

/** The line that says when an event is. */
export function eventWhen(ev: CalEvent, labels: CalendarLabels): string {
  const when = ev.all_day
    ? `${labels.calendarEventWhenDate(new Date(eventDay(ev)))} · ${labels.calendarAllDay}`
    : `${labels.calendarEventWhenDate(new Date(ev.start))} · ${hhmm(ev.start)}${ev.end ? `–${hhmm(ev.end)}` : ""}`;
  return ev.is_recurring ? `${when} · ${labels.calendarRepeats}` : when;
}

/** The event editor over a host-held `EventForm`: what to show, which options exist and how each edit applies. */
export function eventFormModel(form: EventForm, setForm: (form: EventForm | null) => void, labels: CalendarLabels) {
  const update = (patch: Partial<EventForm>) => setForm({ ...form, ...patch });
  return {
    form,
    title: form.id ? labels.calendarEditTitle : labels.calendarNewTitle,
    submitLabel: form.id ? labels.calendarSave : labels.calendarCreate,
    update,
    /** "date" for all-day events, "datetime-local" otherwise. */
    inputType: form.allDay ? ("date" as const) : ("datetime-local" as const),
    startValue: form.allDay ? form.start.slice(0, 10) : form.start,
    endValue: form.allDay ? form.end.slice(0, 10) : form.end,
    setStart: (value: string) => update({ start: form.allDay ? `${value}T09:00` : value }),
    setEnd: (value: string) => update({ end: form.allDay ? `${value}T10:00` : value }),
    repeatOptions: [
      { value: "", label: labels.calendarRepeatNone },
      { value: "DAILY", label: labels.calendarRepeatDaily },
      { value: "WEEKLY", label: labels.calendarRepeatWeekly },
      { value: "MONTHLY", label: labels.calendarRepeatMonthly },
      { value: "YEARLY", label: labels.calendarRepeatYearly },
    ],
    showWeekdays: form.recurrence === "WEEKLY",
    weekdays: WEEKDAYS.map(([code]) => {
      const on = form.recurByday.includes(code);
      return {
        code,
        label: labels.calendarByday[code],
        /** The one letter the day's button shows. */
        initial: labels.calendarByday[code].charAt(0),
        on,
        toggle: () => update({ recurByday: on ? form.recurByday.filter((d) => d !== code) : [...form.recurByday, code] }),
      };
    }),
    showEnds: !!form.recurrence,
    /** The date field that shows under "Ends" for an end on a date, and the count field for an end after N. */
    showUntil: form.recurEnd === "until",
    showCount: form.recurEnd === "count",
    endOptions: [
      { value: "never" as const, label: labels.calendarEndsNever },
      { value: "until" as const, label: labels.calendarEndsOnDate },
      { value: "count" as const, label: labels.calendarEndsAfter },
    ],
    minUntil: form.start.slice(0, 10),
    /** The range of the "Ends after" count. */
    minCount: 1,
    maxCount: MAX_REPEATS,
    showAvailability: !!form.attendees.trim(),
    cancel: () => setForm(null),
  };
}

/** The most repeats an event can be given ("Ends after N"). */
export const MAX_REPEATS = 730;

/** The "Ends after" field as a number; null unless it holds a whole number from 1 to MAX_REPEATS. */
export function repeatCount(text: string): number | null {
  const n = /^\s*\d+\s*$/.test(text) ? Number(text) : 0;
  return n >= 1 && n <= MAX_REPEATS ? n : null;
}

/** The RRULE line of the form's repeat fields; null when it does not repeat. */
export function repeatRule(f: EventForm): string | null {
  if (!f.recurrence) return null;
  const parts = [`FREQ=${f.recurrence}`];
  if (f.recurrence === "WEEKLY" && f.recurByday.length > 0) parts.push(`BYDAY=${f.recurByday.join(",")}`);
  if (f.recurEnd === "until" && f.recurUntil) {
    const ymd = f.recurUntil.replace(/-/g, "");
    parts.push(f.allDay ? `UNTIL=${ymd}` : `UNTIL=${ymd}T235959Z`);
  } else if (f.recurEnd === "count") {
    const n = repeatCount(f.recurCount);
    if (n === null) throw new Error(`COUNT must be a whole number from 1 to ${MAX_REPEATS}`);
    parts.push(`COUNT=${n}`);
  }
  return `RRULE:${parts.join(";")}`;
}

const DAY_MS = 86_400_000;
/** Milliseconds of a form value read as the clock on the wall, whatever the time zone. */
const wallMs = (value: string) => Date.parse(`${value.length === 10 ? `${value}T00:00` : value}Z`);
/** `YYYY-MM-DD` moved by whole days. */
export const shiftDay = (day: string, days: number) => new Date(wallMs(day.slice(0, 10)) + days * DAY_MS).toISOString().slice(0, 10);

/** The form's times as the calendar takes them: instants, or dates for an all-day event, whose end is the
 *  day after its last one. */
export function eventTimes(form: EventForm): { startRfc3339: string; endRfc3339: string } {
  if (!form.allDay) {
    return { startRfc3339: new Date(form.start).toISOString(), endRfc3339: new Date(form.end || form.start).toISOString() };
  }
  const start = form.start.slice(0, 10);
  const last = form.end.slice(0, 10);
  return { startRfc3339: start, endRfc3339: shiftDay(last > start ? last : start, 1) };
}

/** What an edit changed against the form as it opened; empty when nothing did. */
export function eventPatch(form: EventForm, timeZone: string): EventPatch {
  if (!form.original) throw new Error("This event was opened without its original values.");
  const { form: before, series } = form.original;
  const patch: EventPatch = {};
  if (form.summary !== before.summary) patch.summary = form.summary;

  const now = eventTimes(form);
  const then = eventTimes(before);
  const startMoved = now.startRfc3339 !== then.startRfc3339;
  const endMoved = now.endRfc3339 !== then.endRfc3339;
  if (startMoved || endMoved) patch.allDay = form.allDay;
  if (series) {
    if (form.allDay !== before.allDay) throw new Error("A whole series cannot change between all day and set times.");
    const at = (day: string, time: string) => wallMs(form.allDay ? day : time) / 1000;
    if (startMoved || endMoved) {
      patch.series = {
        startShift: at(now.startRfc3339, form.start) - at(then.startRfc3339, before.start),
        endShift: at(now.endRfc3339, form.end || form.start) - at(then.endRfc3339, before.end || before.start),
      };
    }
  } else {
    if (startMoved) patch.startRfc3339 = now.startRfc3339;
    if (endMoved) patch.endRfc3339 = now.endRfc3339;
    if (before.allDay && !form.allDay) patch.timeZone = timeZone;
  }

  const guests = splitGuests(form.attendees);
  const invited = splitGuests(before.attendees);
  const without = (list: string[], other: string[]) =>
    list.filter((email) => !other.some((known) => known.toLowerCase() === email.toLowerCase()));
  const added = without(guests, invited);
  const removed = without(invited, guests);
  if (added.length > 0) patch.addAttendees = added;
  if (removed.length > 0) patch.removeAttendees = removed;

  if (form.reminderMinutes !== before.reminderMinutes && form.reminderMinutes) patch.reminderMinutes = Number(form.reminderMinutes);
  if (form.addMeet !== before.addMeet) patch.addMeet = form.addMeet;
  const rule = repeatRule(form);
  if (rule) patch.recurrence = rule;
  if (series && Object.keys(patch).length > 0) patch.series ??= { startShift: 0, endShift: 0 };
  return patch;
}
