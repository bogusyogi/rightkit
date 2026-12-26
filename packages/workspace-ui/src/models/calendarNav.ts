// The calendar sidebar's behaviour: the mini month and which calendars overlay the grid.
import { useEffect, useState, type RefObject } from "react";
import { useWorkspaceHost, useWorkspaceState } from "../host.js";
import { FIRST_VISIBLE_HOUR, minuteOffset } from "../lib/calendarLayout.js";
import { addDays, startOfDay } from "../lib/calendarUtils.js";
import { useWorkspaceLabels, type WorkspaceModelOptions } from "./labels.js";

export function useMiniMonthModel(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const calCursor = useWorkspaceState((s) => s.calCursor);
  const setCalCursor = useWorkspaceState((s) => s.setCalCursor);
  const d = new Date(calCursor);
  const first = new Date(d.getFullYear(), d.getMonth(), 1);
  const gridStart = addDays(first.getTime(), -first.getDay());
  const [today] = useState(() => startOfDay(Date.now()));
  const cursorDay = startOfDay(calCursor);
  const month = d.getMonth();

  function shiftMonth(dir: -1 | 1) {
    setCalCursor(new Date(d.getFullYear(), d.getMonth() + dir, Math.min(d.getDate(), 28)).getTime());
  }

  return {
    title: labels.calendarMonthTitle(d),
    weekdays: labels.calendarMiniWeekdays,
    previousMonth: () => shiftMonth(-1),
    nextMonth: () => shiftMonth(1),
    cells: Array.from({ length: 42 }, (_, i) => {
      const ms = addDays(gridStart, i);
      const cell = new Date(ms);
      return {
        ms,
        day: cell.getDate(),
        inMonth: cell.getMonth() === month,
        isToday: ms === today,
        selected: ms === cursorDay,
        select: () => setCalCursor(ms),
      };
    }),
  };
}

/** The id of the "every calendar" row. */
export const ALL_CALENDARS_ID = "__all";

export function useCalendarNavModel(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const setPref = useWorkspaceHost().savePreference;
  const calendars = useWorkspaceState((s) => s.calendars);
  const selectedCal = useWorkspaceState((s) => s.selectedCal);
  const shownCals = useWorkspaceState((s) => s.shownCals);
  const setShownCals = useWorkspaceState((s) => s.setShownCals);
  const setEventSeed = useWorkspaceState((s) => s.setEventSeed);

  const allIds = calendars.map((c) => c.id);
  const allShown = calendars.length > 0 && shownCals.length === calendars.length;

  function persist(next: string[]) {
    setShownCals(next);
    setPref("shownCals", next);
  }
  /** Checkbox: add/remove one calendar from the overlay set (fine multi-select). */
  function toggle(calId: string) {
    setShownCals((prev) => {
      const next = prev.includes(calId) ? prev.filter((c) => c !== calId) : [...prev, calId];
      setPref("shownCals", next);
      return next;
    });
  }
  /** Row click: show only this calendar. */
  function solo(calId: string) {
    persist([calId]);
  }
  /** "All calendars": combine every calendar into one view. */
  function showAll() {
    persist(allIds);
  }

  const calendarRows = calendars.map((c) => ({
    id: c.id,
    label: c.summary,
    ariaLabel: labels.calendarShowOnly(c.summary),
    /** The calendar's own colour from the service; empty when it has none. */
    color: c.background_color,
    checked: shownCals.length ? shownCals.includes(c.id) : c.id === selectedCal,
    toggle: () => toggle(c.id),
  }));

  return {
    all: { id: ALL_CALENDARS_ID, label: labels.calendarAllCalendars, ariaLabel: labels.calendarCombineAll },
    calendars: calendarRows,
    /** The check box of the calendar row `id`, or undefined when `id` is not one of the calendars. */
    checkFor: (id: string): { checked: boolean; onChange: () => void } | undefined => {
      const row = calendarRows.find((r) => r.id === id);
      return row && { checked: row.checked, onChange: row.toggle };
    },
    /** The highlighted row: every calendar, a single one, or none (""). */
    activeId: allShown ? ALL_CALENDARS_ID : shownCals.length === 1 ? shownCals[0] : "",
    navigate: (id: string) => (id === ALL_CALENDARS_ID ? showAll() : solo(id)),
    createEvent: () => setEventSeed({ summary: "", withMeet: false }),
  };
}

/** A day or week grid, whose hours are `hourHeight` tall, opens scrolled to the first visible hour. */
export function useFirstVisibleHour(ref: RefObject<HTMLElement | null>, hourHeight: number): void {
  useEffect(() => {
    if (ref.current) ref.current.scrollTop = minuteOffset(FIRST_VISIBLE_HOUR * 60, hourHeight);
  }, []);
}
