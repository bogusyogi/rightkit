// The calendar view's behaviour: loading, paging, the event details, the editor and recurring-event scopes.
// Call it once per calendar surface; it loads on mount and on account change.
import { useEffect, useRef, useState } from "react";
import type { CalEvent, EventForm } from "../client.js";
import { useWorkspaceClient, useWorkspaceHost, useWorkspaceState } from "../host.js";
import { calendarDays, eventFormModel, eventPatch, eventTimes, eventTitle, eventWhen, repeatCount, repeatRule, shiftDay, slotAt, splitGuests } from "../lib/calendarLayout.js";
import { addDays, rangeFor, startOfDay, startOfWeek } from "../lib/calendarUtils.js";
import { latestFor } from "../lib/latest.js";
import { useWorkspaceLabels, type WorkspaceModelOptions } from "./labels.js";

const CALENDAR_VIEWS = ["month", "week", "day"] as const;

export function useCalendarModel(o: WorkspaceModelOptions = {}) {
  const labels = useWorkspaceLabels(o.labels);
  const [recurScope, setRecurScope] = useState<{ ev: CalEvent; mode: "edit" | "delete" } | null>(null);
  const { listCalendars, listEvents, createEvent, updateEvent, deleteEvent, truncateEventSeries, rsvpEvent, freeBusy, openExternal } = useWorkspaceClient();
  const showDialog = useWorkspaceHost().dialog;
  const setPref = useWorkspaceHost().savePreference;
  const activeAccount = useWorkspaceState((s) => s.activeAccount);
  const setErr = useWorkspaceHost().reportError;
  const showUndo = useWorkspaceHost().notify;
  const setCalendars = useWorkspaceState((s) => s.setCalendars);
  const selectedCal = useWorkspaceState((s) => s.selectedCal);
  const setSelectedCal = useWorkspaceState((s) => s.setSelectedCal);
  const shownCals = useWorkspaceState((s) => s.shownCals);
  const setShownCals = useWorkspaceState((s) => s.setShownCals);
  const calView = useWorkspaceState((s) => s.calView);
  const setCalView = useWorkspaceState((s) => s.setCalView);
  const calCursor = useWorkspaceState((s) => s.calCursor);
  const setCalCursor = useWorkspaceState((s) => s.setCalCursor);
  const events = useWorkspaceState((s) => s.events);
  const setEvents = useWorkspaceState((s) => s.setEvents);
  const openEvent = useWorkspaceState((s) => s.openEvent);
  const setOpenEvent = useWorkspaceState((s) => s.setOpenEvent);
  const eventForm = useWorkspaceState((s) => s.eventForm);
  const setEventForm = useWorkspaceState((s) => s.setEventForm);
  const freeBusyMsg = useWorkspaceState((s) => s.freeBusyMsg);
  const setFreeBusyMsg = useWorkspaceState((s) => s.setFreeBusyMsg);
  const calendarBusy = useWorkspaceState((s) => s.calendarBusy);
  const setCalendarBusy = useWorkspaceState((s) => s.setCalendarBusy);
  const eventSeed = useWorkspaceState((s) => s.eventSeed);
  const setEventSeed = useWorkspaceState((s) => s.setEventSeed);
  const [calendarNow] = useState(() => {
    const now = new Date();
    return {
      today: startOfDay(now.getTime()),
      minute: now.getHours() * 60 + now.getMinutes(),
    };
  });
  const store = useWorkspaceHost().useState;
  const eventLoads = latestFor(store, "events");
  const calendarLoads = latestFor(store, "calendars");
  const busyLoads = latestFor(store, "calendarBusy");
  const freeBusyAsks = latestFor(store, "freeBusy");
  async function loadEvents(account: string, cals: string[], min: string, max: string) {
    const isLatest = eventLoads.take();
    const ownsBusy = busyLoads.take();
    setCalendarBusy(true);
    try {
      const lists = await Promise.all(
        cals.map((c) => listEvents(account, c, min, max).catch(() => []))
      );
      if (!isLatest()) return;
      setEvents(lists.flat().sort((a, b) => {
        const ax = a.start ? new Date(a.start).getTime() : 0;
        const bx = b.start ? new Date(b.start).getTime() : 0;
        return ax - bx;
      }));
    } catch (e) {
      if (isLatest()) setErr(String(e));
    } finally {
      if (ownsBusy()) setCalendarBusy(false);
    }
  }
  async function reloadEvents() {
    if (!activeAccount) return;
    const [minMs, maxMs] = rangeFor(calCursor, calView);
    const min = new Date(minMs).toISOString();
    const max = new Date(maxMs).toISOString();
    const cals = Array.from(new Set(shownCals.length ? shownCals : [selectedCal]));
    eventLoads.again = () => loadEvents(activeAccount, cals, min, max);
    await eventLoads.again();
  }
  /** After a change: the period and account on screen now, which may no longer be this render's. */
  async function reloadAfterChange() {
    await eventLoads.again?.();
  }
  function toLocalInput(s: string): string {
    try {
      const d = new Date(s);
      return new Date(d.getTime() - d.getTimezoneOffset() * 60000).toISOString().slice(0, 16);
    } catch {
      return "";
    }
  }
  /** Google ends an all-day event on the day after its last one. */
  function lastDay(ev: CalEvent) {
    const last = shiftDay(ev.end, -1);
    return last > ev.start.slice(0, 10) ? last : ev.start.slice(0, 10);
  }
  function fillEditForm(ev: CalEvent, targetId: string) {
    setRecurScope(null);
    freeBusyAsks.take();
    const form: EventForm = {
      id: targetId,
      calendarId: ev.calendar_id || selectedCal,
      summary: ev.summary,
      start: ev.all_day ? `${ev.start.slice(0, 10)}T09:00` : toLocalInput(ev.start),
      end: ev.all_day ? `${lastDay(ev)}T10:00` : toLocalInput(ev.end),
      allDay: ev.all_day,
      attendees: ev.attendees.map((a) => a.email).join(", "),
      reminderMinutes: "",
      addMeet: !!ev.meet_link,
      recurrence: "",
      recurEnd: "never",
      recurUntil: "",
      recurCount: "",
      recurByday: [],
    };
    setEventForm({ ...form, original: { form, series: targetId !== ev.id } });
    setFreeBusyMsg("");
  }
  /** Open the new/edit form. `seedDay` (ms) pre-dates a new event from a grid click. */
  function openEventForm(ev?: CalEvent, prefillSummary?: string, withMeet = false, seedDay?: number) {
    setOpenEvent(null);
    if (ev) {
      if (ev.is_recurring && ev.recurring_event_id) {
        setRecurScope({ ev, mode: "edit" });
        return;
      }
      fillEditForm(ev, ev.id);
      return;
    }
    // seedDay is the exact start time for a grid-click (month cells pass 9am,
    // the time grid passes the clicked hour); otherwise round to the next hour.
    const base = seedDay !== undefined ? new Date(seedDay) : new Date();
    if (seedDay === undefined) base.setMinutes(0, 0, 0);
    const start = new Date(base.getTime() - base.getTimezoneOffset() * 60000);
    const end = new Date(start.getTime() + 3600000);
    freeBusyAsks.take();
    setEventForm({
      summary: prefillSummary ?? "",
      start: start.toISOString().slice(0, 16),
      end: end.toISOString().slice(0, 16),
      allDay: false,
      attendees: "",
      reminderMinutes: "10",
      addMeet: withMeet,
      recurrence: "",
      recurEnd: "never",
      recurUntil: "",
      recurCount: "",
      recurByday: [],
    });
    setFreeBusyMsg("");
  }
  async function checkAvailability() {
    if (!activeAccount || !eventForm) return;
    const guests = splitGuests(eventForm.attendees);
    const isLatest = freeBusyAsks.take();
    if (guests.length === 0) {
      setFreeBusyMsg(labels.calendarNeedsGuests);
      return;
    }
    const startIso = eventForm.allDay ? `${eventForm.start.slice(0, 10)}T00:00:00Z` : new Date(eventForm.start).toISOString();
    const endIso = eventForm.allDay ? `${eventForm.end.slice(0, 10)}T23:59:59Z` : new Date(eventForm.end || eventForm.start).toISOString();
    setFreeBusyMsg(labels.calendarCheckingAvailability);
    try {
      const res = await freeBusy(activeAccount, guests, startIso, endIso);
      const busy = res.filter((r) => r.busy.length > 0).map((r) => r.calendar_id);
      if (isLatest()) setFreeBusyMsg(busy.length === 0 ? labels.calendarAllFree : labels.calendarBusyGuests(busy));
    } catch (e) {
      if (isLatest()) setFreeBusyMsg(String(e));
    }
  }
  async function submitEvent() {
    if (!activeAccount || !eventForm) return;
    if (!eventForm.summary.trim() || !eventForm.start) {
      setErr(labels.calendarNeedsTitleAndStart);
      return;
    }
    const f = eventForm;
    // A new event and an edit both send the repeat rule.
    if (f.recurrence && f.recurEnd === "count" && repeatCount(f.recurCount) === null) {
      setErr(labels.calendarNeedsRepeatCount);
      return;
    }
    const timeZone = Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
    try {
      if (f.id) {
        const patch = eventPatch(f, timeZone);
        if (Object.keys(patch).length === 0) {
          setEventForm(null);
          return;
        }
        await updateEvent(activeAccount, f.calendarId || selectedCal, f.id, patch);
      } else {
        await createEvent(activeAccount, selectedCal, {
          summary: f.summary,
          ...eventTimes(f),
          allDay: f.allDay,
          timeZone,
          attendees: splitGuests(f.attendees),
          reminderMinutes: f.reminderMinutes ? Number(f.reminderMinutes) : null,
          addMeet: f.addMeet,
          recurrence: repeatRule(f),
        });
      }
      setEventForm(null);
      await reloadAfterChange();
      showUndo(f.id ? labels.calendarEventUpdated : labels.calendarEventCreated);
    } catch (e) {
      setErr(String(e));
    }
  }
  function performDelete(ev: CalEvent, targetId: string) {
    if (!activeAccount) return;
    setRecurScope(null);
    deleteEvent(activeAccount, ev.calendar_id || selectedCal, targetId)
      .then(() => {
        setOpenEvent(null);
        return reloadAfterChange();
      })
      .then(() => showUndo(labels.calendarEventDeleted))
      .catch((e) => setErr(String(e)));
  }
  function performTruncate(ev: CalEvent) {
    if (!activeAccount) return;
    setRecurScope(null);
    truncateEventSeries(activeAccount, ev.calendar_id || selectedCal, ev.recurring_event_id, ev.start)
      .then(() => {
        setOpenEvent(null);
        return reloadAfterChange();
      })
      .then(() => showUndo(labels.calendarSeriesTruncated))
      .catch((e) => setErr(String(e)));
  }
  async function deleteEv(ev: CalEvent) {
    if (!activeAccount) return;
    if (ev.is_recurring && ev.recurring_event_id) {
      setRecurScope({ ev, mode: "delete" });
      return;
    }
    if ((await showDialog({ kind: "confirm", message: labels.calendarConfirmDelete(ev.summary) })) !== "ok") return;
    performDelete(ev, ev.id);
  }
  function rsvp(ev: CalEvent, response: string) {
    if (!activeAccount) return;
    rsvpEvent(activeAccount, ev.calendar_id || selectedCal, ev.id, activeAccount, response)
      .then(() => reloadAfterChange())
      .then(() => {
        setOpenEvent(null);
        showUndo(labels.calendarResponded(response));
      })
      .catch((e) => setErr(String(e)));
  }
  // Load calendars once per account; pick the primary as the create target.
  useEffect(() => {
    setEventForm(null);
    setOpenEvent(null);
    freeBusyAsks.take();
    if (calendarLoads.switched(activeAccount)) {
      setCalendars([]);
      setSelectedCal("primary");
    }
    const isLatest = calendarLoads.take();
    if (!activeAccount) return;
    const ownsBusy = busyLoads.take();
    setCalendarBusy(true);
    listCalendars(activeAccount)
      .then((cals) => {
        if (!isLatest()) return;
        setCalendars(cals);
        const cal = cals.find((c) => c.primary)?.id || cals[0]?.id || "primary";
        setSelectedCal(cal);
        // Keep the user's chosen subset as far as this account has those calendars. With
        // none left, or none chosen, show ALL of them, so the grid isn't blank when events
        // live on secondary calendars.
        const all = cals.map((c) => c.id);
        if (all.length === 0) return;
        setShownCals((prev) => {
          const kept = prev.filter((id) => all.includes(id));
          if (kept.length > 0 && kept.length === prev.length) return prev;
          const next = kept.length > 0 ? kept : all;
          setPref("shownCals", next);
          return next;
        });
      })
      .catch((e) => {
        if (isLatest()) setErr(String(e));
      })
      .finally(() => {
        if (ownsBusy()) setCalendarBusy(false);
      });
    // eslint-disable-next-line react-hooks/exhaustive-deps -- setEventForm/setOpenEvent/setErr/setSelectedCal/setShownCals are store setters; tracking them would refetch calendars on every render instead of only on account change.
  }, [activeAccount]);
  // Re-fetch whenever the focused period, view, account, or visible calendars change.
  useEffect(() => {
    if (eventLoads.switched(activeAccount)) setEvents([]);
    if (!activeAccount) {
      eventLoads.take();
      eventLoads.again = undefined;
      busyLoads.take();
      setCalendarBusy(false);
      return;
    }
    reloadEvents();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reloadEvents is a plain function redefined every render (closes over selectedCal/setErr); tracking it would refetch events on every render instead of only on the five real scope inputs.
  }, [activeAccount, calCursor, calView, shownCals, selectedCal]);
  // "Create event from email" / "Schedule meeting" → open the prefilled form.
  useEffect(() => {
    if (!eventSeed) return;
    const id = window.setTimeout(() => {
      openEventForm(undefined, eventSeed.summary, eventSeed.withMeet, eventSeed.start);
      setEventSeed(null);
    }, 0);
    return () => window.clearTimeout(id);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- openEventForm/setEventSeed are recreated every render; tracking them would clear+rearm the timeout on every render instead of only when a new eventSeed arrives.
  }, [eventSeed]);
  function step(dir: -1 | 1) {
    const d = new Date(calCursor);
    if (calView === "day") setCalCursor(addDays(calCursor, dir));
    else if (calView === "week") setCalCursor(addDays(calCursor, dir * 7));
    else setCalCursor(new Date(d.getFullYear(), d.getMonth() + dir, Math.min(d.getDate(), 28)).getTime());
  }
  // Wheel over the grid pages the period, throttled so one gesture = one step
  // rather than flying through months.
  const wheelLock = useRef(0);
  function onWheel(deltaY: number) {
    if (Math.abs(deltaY) < 4) return;
    const now = Date.now();
    if (now - wheelLock.current < 320) return;
    wheelLock.current = now;
    step(deltaY > 0 ? 1 : -1);
  }
  function pickView(v: "month" | "week" | "day") {
    setCalView(v);
    setPref("calView", v);
  }
  const headerLabel = (() => {
    if (calView === "day") return labels.calendarDayTitle(new Date(calCursor));
    if (calView === "week") {
      return labels.calendarWeekTitle(new Date(startOfWeek(calCursor)), new Date(addDays(startOfWeek(calCursor), 6)));
    }
    return labels.calendarMonthTitle(new Date(calCursor));
  })();
  const viewLabel = { month: labels.calendarViewMonth, week: labels.calendarViewWeek, day: labels.calendarViewDay };

  const details = openEvent && {
    event: openEvent,
    title: eventTitle(openEvent, labels),
    when: eventWhen(openEvent, labels),
    guests: openEvent.attendees.length > 0 ? labels.calendarGuests(openEvent.attendees.length) : null,
    canJoin: !!openEvent.meet_link,
    join: () => openExternal(openEvent.meet_link).catch((e) => setErr(String(e))),
    canRespond: !!openEvent.my_response,
    respond: (response: "accepted" | "tentative" | "declined") => rsvp(openEvent, response),
    edit: () => openEventForm(openEvent),
    remove: () => deleteEv(openEvent),
    close: () => setOpenEvent(null),
  };

  const editor = eventForm && {
    ...eventFormModel(eventForm, setEventForm, labels),
    availability: freeBusyMsg,
    checkAvailability,
    submit: submitEvent,
  };

  const recurrence = recurScope && (() => {
    const { ev, mode } = recurScope;
    const choices: { id: "one" | "following" | "all"; label: string; run: () => void }[] = [
      { id: "one", label: labels.calendarRecurOne, run: () => (mode === "edit" ? fillEditForm(ev, ev.id) : performDelete(ev, ev.id)) },
    ];
    if (mode === "delete") choices.push({ id: "following", label: labels.calendarRecurFollowing, run: () => performTruncate(ev) });
    choices.push({ id: "all", label: labels.calendarRecurAll, run: () => (mode === "edit" ? fillEditForm(ev, ev.recurring_event_id) : performDelete(ev, ev.recurring_event_id)) });
    return {
      mode,
      title: mode === "edit" ? labels.calendarRecurEditTitle : labels.calendarRecurDeleteTitle,
      message: labels.calendarRecurPrompt(ev.summary),
      choices,
      close: () => setRecurScope(null),
    };
  })();

  return {
    activeAccount,
    busy: calendarBusy,
    view: calView,
    viewOptions: CALENDAR_VIEWS.map((value) => ({ value, label: viewLabel[value] })),
    pickView,
    cursor: calCursor,
    /** The columns of the week and day views. */
    days: calendarDays(calCursor, calView),
    today: calendarNow.today,
    nowMinute: calendarNow.minute,
    events,
    headerLabel,
    goToday: () => setCalCursor(Date.now()),
    step,
    onWheel,
    showEvent: setOpenEvent,
    /** A click on a month cell: a new event at 9 in the morning. */
    newEventOnDay: (ms: number) => openEventForm(undefined, undefined, false, slotAt(ms, 9, 1)),
    /** A click on a time slot. */
    newEventAt: (ms: number) => openEventForm(undefined, undefined, false, ms),
    openEventForm,
    /** The open event's details, or null. */
    details,
    /** The event editor, or null. */
    editor,
    /** The "which events of the series" question, or null. */
    recurrence,
    // The parts the event dialogs of this package take as props.
    openEvent,
    setOpenEvent,
    eventForm,
    setEventForm,
    freeBusyMsg,
    checkAvailability,
    submitEvent,
    deleteEvent: deleteEv,
    rsvp,
  };
}
