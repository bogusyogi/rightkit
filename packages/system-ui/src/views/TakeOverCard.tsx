// The chat card that opens one existing device and session. It says "Take Over" only for a hand-off the runner
// confirmed; otherwise it opens the desktop and promises nothing. Markup only: the host passes every word.
import type { ReactElement } from "react";

export type TakeOverOffer = "take_over" | "open_desktop" | "expired" | "device_gone" | "session_gone";
export type TakeOverPhase = "offered" | "opened" | "paused" | "reread" | "done";

/** The gateway's card: what it offers now and where it is. */
export interface TakeOverView {
  target: { device: string; session: string };
  offer: TakeOverOffer;
  phase: TakeOverPhase;
  expires: number;
}

export type TakeOverStatus = "expired" | "device_gone" | "session_gone" | "paused" | "reread" | "done" | "opened";

export interface TakeOverCardState {
  action: "take_over" | "open_desktop" | "resume" | null;
  status: TakeOverStatus | null;
}

/** `now` is in unix seconds. A held hand-off outlives the card's expiry and a lost device: only Resume ends it. */
export function takeOverCardState(view: TakeOverView, now: number): TakeOverCardState {
  if (view.phase === "paused") return { action: "resume", status: view.offer === "device_gone" ? "device_gone" : "paused" };
  if (view.phase !== "offered") return { action: null, status: view.phase };
  if (now >= view.expires) return { action: null, status: "expired" };
  if (view.offer === "take_over" || view.offer === "open_desktop") return { action: view.offer, status: null };
  return { action: null, status: view.offer };
}

export interface TakeOverWords {
  takeOver: string;
  openDesktop: string;
  resume: string;
  status: Record<TakeOverStatus, string>;
}

export function TakeOverCard({ view, now, title, words, busy, onOpen, onResume }: {
  view: TakeOverView;
  now: number;
  title: string;
  words: TakeOverWords;
  busy?: boolean;
  onOpen: (target: TakeOverView["target"]) => void;
  onResume: (target: TakeOverView["target"]) => void;
}): ReactElement {
  const { action, status } = takeOverCardState(view, now);
  const label = action === "take_over" ? words.takeOver : action === "resume" ? words.resume : words.openDesktop;
  return (
    <div className="rk-takeover-card">
      <p>{title}</p>
      {status && <p role="status">{words.status[status]}</p>}
      {action && (
        <button type="button" disabled={busy} onClick={() => (action === "resume" ? onResume : onOpen)(view.target)}>
          {label}
        </button>
      )}
    </div>
  );
}
