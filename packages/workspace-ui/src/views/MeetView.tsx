// Meet — a landing surface (parity with meet.google.com's home): start an
// instant meeting, join with a code, email a link, or schedule in Calendar.
// The live video call is Google's WebRTC client, so starting/joining launches it
// externally (openExternal) — every desktop client does this.
import { Icon } from "../icons.js";

import { Button, Input } from "@rightkit/react-shell/react";
import { useMeetModel } from "../models/meet.js";
import { useViewLabels } from "./viewLabels.js";

export function MeetView() {
  const meet = useMeetModel({ labels: useViewLabels() });

  return (
    <div className="meetview">
      <div className="meet-hero">
        <div className="meet-mark"><Icon name="video" size={40} /></div>
        <h1 className="meet-title">Video calls and meetings for everyone</h1>
        <p className="meet-sub">Connect, collaborate, and celebrate from anywhere with Google Meet. The call opens in your browser, where you're already signed in.</p>

        <div className="meet-actions">
          <Button variant="primary" className="meet-start" disabled={!meet.canStart} onClick={meet.startInstant}>
            <Icon name="video" size={18} /> {meet.startLabel}
          </Button>
          <div className="meet-join">
            <Icon name="people" size={18} className="meet-join-ic" />
            <Input
              className="meet-code"
              placeholder="Enter a code or link"
              value={meet.code}
              onChange={(e) => meet.setCode(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") meet.join(); }}
            />
            <Button variant="ghost" size="sm" className="meet-join-btn" disabled={!meet.canJoin} onClick={meet.join}>Join</Button>
          </div>
        </div>

        <div className="meet-secondary">
          <Button variant="ghost" disabled={meet.disabled} onClick={meet.schedule}>
            <Icon name="calendar" size={16} /> Schedule in Calendar
          </Button>
          <Button variant="ghost" disabled={meet.disabled} onClick={meet.emailLink}>
            <Icon name="draft" size={16} /> Email a meeting link
          </Button>
        </div>
      </div>
    </div>
  );
}
