import { Button, IconButton, Dialog, SegmentedControl } from "@rightkit/react-shell/react";
import { memo } from "react";
import { Icon } from "../icons.js";
import { MonthGrid, TimeGrid } from "./CalendarGrids.js";
import { CalendarEventFormModal } from "./CalendarEventFormModal.js";
import { CalendarEventPopover } from "./CalendarEventPopover.js";
import { HostAccountSwitcher } from "../host.js";
import { useCalendarModel } from "../models/calendar.js";
import { useViewLabels } from "./viewLabels.js";
function CalendarViewInner() {
  const calendar = useCalendarModel({ labels: useViewLabels() });
  const { openEvent, eventForm, recurrence } = calendar;

  return (
    <div className="calview">
      <div className="cal-bar">
        <Button variant="ghost" className="cal-today" onClick={calendar.goToday}>Today</Button>
        <IconButton label="Previous" className="cal-step" title="Previous" onClick={() => calendar.step(-1)}>
          <Icon name="chevron-left" size={18} />
        </IconButton>
        <IconButton label="Next" className="cal-step" title="Next" onClick={() => calendar.step(1)}>
          <Icon name="chevron-right" size={18} />
        </IconButton>
        <h2 className="cal-label">{calendar.headerLabel}</h2>
        <div className="cal-bar-spacer" />
        <div className="cal-viewtoggle">
          <SegmentedControl
            label="Calendar view"
            value={calendar.view}
            options={calendar.viewOptions}
            onChange={(v) => calendar.pickView(v)}
          />
        </div>
        <HostAccountSwitcher />
      </div>
      <div className="cal-grid" onWheel={(e) => calendar.onWheel(e.deltaY)}>
        {calendar.view === "month" ? (
          <MonthGrid
            cursor={calendar.cursor}
            events={calendar.events}
            today={calendar.today}
            onDay={calendar.newEventOnDay}
            onEvent={calendar.showEvent}
          />
        ) : (
          <TimeGrid
            days={calendar.days}
            events={calendar.events}
            today={calendar.today}
            nowMin={calendar.nowMinute}
            onSlot={calendar.newEventAt}
            onEvent={calendar.showEvent}
          />
        )}
      </div>
      {openEvent && (
        <CalendarEventPopover
          openEvent={openEvent}
          setOpenEvent={calendar.setOpenEvent}
          openEventForm={calendar.openEventForm}
          deleteEv={calendar.deleteEvent}
          rsvp={calendar.rsvp}
        />
      )}
      {eventForm && (
        <CalendarEventFormModal
          eventForm={eventForm}
          setEventForm={calendar.setEventForm}
          freeBusyMsg={calendar.freeBusyMsg}
          checkAvailability={calendar.checkAvailability}
          submitEvent={calendar.submitEvent}
        />
      )}
      {recurrence && (
        <Dialog title={recurrence.title} width={420} onClose={recurrence.close}>
            <p className="hint">{recurrence.message}</p>
            <div className="recur-choices">
              {recurrence.choices.map((choice) => (
                <Button key={choice.id} variant="primary" onClick={choice.run}>{choice.label}</Button>
              ))}
            </div>
        </Dialog>
      )}
    </div>
  );
}
export const CalendarView = memo(CalendarViewInner);
