import { Button, Dialog, Input, Checkbox, Select } from "@rightkit/react-shell/react";
import { eventFormModel } from "../lib/calendarLayout.js";
import { useViewLabels } from "./viewLabels.js";
import type { EventForm } from "../client.js";

type CalendarEventFormModalProps = {
  eventForm: EventForm;
  setEventForm: (form: EventForm | null) => void;
  freeBusyMsg: string;
  checkAvailability: () => void;
  submitEvent: () => void;
};

export function CalendarEventFormModal({
  eventForm,
  setEventForm,
  freeBusyMsg,
  checkAvailability,
  submitEvent,
}: CalendarEventFormModalProps) {
  const editor = eventFormModel(eventForm, setEventForm, useViewLabels());
  return (
    <Dialog title={editor.title} width={460} onClose={editor.cancel}>
        <div className="ws-form">
          <Input
            className="event-title-input"
            placeholder="Add title"
            autoFocus
            value={eventForm.summary}
            onChange={(e) => editor.update({ summary: e.target.value })}
          />
          <label className="ws-form-row">
            <span>Start</span>
            <Input
              type={editor.inputType}
              value={editor.startValue}
              onChange={(e) => editor.setStart(e.target.value)}
            />
          </label>
          <label className="ws-form-row">
            <span>End</span>
            <Input
              type={editor.inputType}
              value={editor.endValue}
              onChange={(e) => editor.setEnd(e.target.value)}
            />
          </label>
          <div className="label-toggle">
            <Checkbox label="All day" checked={eventForm.allDay} onChange={(on) => editor.update({ allDay: on })} />
          </div>
          <Input
            placeholder="Guests (comma-separated emails)"
            value={eventForm.attendees}
            onChange={(e) => editor.update({ attendees: e.target.value })}
          />
          <label className="ws-form-row">
            <span>Remind (min before)</span>
            <Input type="number" style={{ width: 80 }} value={eventForm.reminderMinutes} onChange={(e) => editor.update({ reminderMinutes: e.target.value })} />
          </label>
          <div className="label-toggle">
            <Checkbox label="Add Google Meet video call" checked={eventForm.addMeet} onChange={(on) => editor.update({ addMeet: on })} />
          </div>
          <label className="ws-form-row">
            <span>Repeats</span>
            <Select
              label="Repeats"
              value={eventForm.recurrence}
              options={editor.repeatOptions}
              onChange={(v) => editor.update({ recurrence: v })}
            />
          </label>
          {editor.showWeekdays && (
            <div className="ws-form-row">
              <span>On</span>
              <div className="byday-row">
                {editor.weekdays.map(({ code, label, on, toggle }) => (
                  <Button variant="ghost"
                    key={code}
                    type="button"
                    className={`chip ${on ? "on" : ""}`}
                    title={label}
                    onClick={toggle}
                  >
                    {label[0]}
                  </Button>
                ))}
              </div>
            </div>
          )}
          {editor.showEnds && (
            <div className="ws-form-row">
              <span>Ends</span>
              <Select
                label="Ends"
                value={eventForm.recurEnd}
                options={editor.endOptions}
                onChange={(v) => editor.update({ recurEnd: v })}
              />
              {eventForm.recurEnd === "until" && (
                <Input type="date" min={editor.minUntil} value={eventForm.recurUntil} onChange={(e) => editor.update({ recurUntil: e.target.value })} />
              )}
              {eventForm.recurEnd === "count" && (
                <span className="recur-count">
                  <Input type="number" min={1} max={999} value={eventForm.recurCount} onChange={(e) => editor.update({ recurCount: e.target.value })} />
                  occurrences
                </span>
              )}
            </div>
          )}
          {editor.showAvailability && (
            <div className="ws-form-row">
              <Button variant="ghost" size="sm" onClick={checkAvailability}>Check availability</Button>
              {freeBusyMsg && <span className="hint">{freeBusyMsg}</span>}
            </div>
          )}
          <div className="ws-form-foot">
            <Button variant="primary" onClick={submitEvent}>{editor.submitLabel}</Button>
            <Button variant="ghost" size="sm" onClick={editor.cancel}>Cancel</Button>
          </div>
        </div>
    </Dialog>
  );
}
