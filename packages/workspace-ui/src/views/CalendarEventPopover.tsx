import { Button, Dialog } from "@rightkit/react-shell/react";
import { eventWhen } from "../lib/calendarLayout.js";
import { useViewLabels } from "./viewLabels.js";
import { useWorkspaceClient, useWorkspaceHost } from "../host.js";
import type { CalEvent } from "../client.js";

type CalendarEventPopoverProps = {
  openEvent: CalEvent;
  setOpenEvent: (ev: CalEvent | null) => void;
  openEventForm: (ev: CalEvent) => void;
  deleteEv: (ev: CalEvent) => void;
  rsvp: (ev: CalEvent, response: string) => void;
};

export function CalendarEventPopover({
  openEvent,
  setOpenEvent,
  openEventForm,
  deleteEv,
  rsvp,
}: CalendarEventPopoverProps) {
  const { openExternal } = useWorkspaceClient();
  const setErr = useWorkspaceHost().reportError;
  const labels = useViewLabels();
  return (
    <Dialog title={openEvent.summary || labels.calendarUntitled} width={420} onClose={() => setOpenEvent(null)}>
        <p className="event-when">{eventWhen(openEvent, labels)}</p>
        {openEvent.location && <p className="hint">{openEvent.location}</p>}
        {openEvent.description && <p className="event-desc">{openEvent.description}</p>}
        {openEvent.attendees.length > 0 && (
          <p className="hint">{labels.calendarGuests(openEvent.attendees.length)}</p>
        )}
        <div className="ws-detail-actions">
          {openEvent.meet_link && (
            <Button variant="primary" size="sm" onClick={() => openExternal(openEvent.meet_link).catch((e) => setErr(String(e)))}>Join Meet</Button>
          )}
          {openEvent.my_response && (
            <>
              <Button variant="ghost" size="sm" onClick={() => rsvp(openEvent, "accepted")}>Yes</Button>
              <Button variant="ghost" size="sm" onClick={() => rsvp(openEvent, "tentative")}>Maybe</Button>
              <Button variant="ghost" size="sm" onClick={() => rsvp(openEvent, "declined")}>No</Button>
            </>
          )}
          <Button variant="ghost" size="sm" onClick={() => openEventForm(openEvent)}>Edit</Button>
          <Button variant="danger" size="sm" onClick={() => deleteEv(openEvent)}>Delete</Button>
        </div>
    </Dialog>
  );
}
