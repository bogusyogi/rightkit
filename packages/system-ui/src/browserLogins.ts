// Sign-ins a paired computer's agent is waiting for: the wire types, the refresh state machine, approve and deny, and the
// live page the owner drives while a session needs them. The host draws every row and owns every word.
import { useCallback, useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type WheelEvent } from "react";
import { errText } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

export interface BrowserDevice {
  id: string;
  name: string;
}

export interface BrowserRequest {
  id: string;
  sites: string[];
  reason: string;
  chat: string;
}

export interface BrowserSession {
  session: string;
  sites: string[];
  chat: string;
  state: string;
}

export interface BrowserFrame {
  seq: number;
  jpeg_b64: string;
  width: number;
  height: number;
  url: string;
  title: string;
}

export type BrowserInput =
  | { type: "click"; x: number; y: number }
  | { type: "text"; text: string }
  | { type: "key"; key: string }
  | { type: "scroll"; dy: number };

export interface BrowserLoginsClient {
  pending(device: string): Promise<unknown>;
  sessions(device: string): Promise<unknown>;
  /** The list in an answer; throws when the answer is not a list. */
  rows<T>(answer: unknown): T[];
  challenge(device: string, request: string): Promise<{ nonce?: string } | null | undefined>;
  approve(device: string, request: string, nonce: string): Promise<unknown>;
  deny(device: string, request: string): Promise<unknown>;
  frame(device: string, session: string, after: number): Promise<BrowserFrame | null | undefined>;
  input(device: string, session: string, events: BrowserInput[]): Promise<unknown>;
  done(device: string, session: string): Promise<unknown>;
}

/** A problem to show: the host error's own text, or the host's word for a problem the host found itself. */
export type LoginProblem = { kind: "text"; text: string } | { kind: "key"; key: "noApprovalNonce" };

/** What one paired device has waiting: its sign-in requests, its sessions, and the problem reading them. */
export interface DeviceLogins {
  requests: BrowserRequest[];
  sessions: BrowserSession[];
  problem: LoginProblem | null;
}

const REFRESH_MS = 5000;
const FRAME_MS = 250;
const WHEEL_MS = 120;
const FORWARDED_KEYS = new Set(["Tab", "Backspace", "Enter"]);

class MissingNonce extends Error {}

function problemOf(e: unknown): LoginProblem {
  return e instanceof MissingNonce ? { kind: "key", key: "noApprovalNonce" } : { kind: "text", text: errText(e) };
}

/** The list in a host's answer. Throws `shapeError` when it is not a list. */
export function listAnswer<T>(answer: unknown, shapeError: string): T[] {
  if (!Array.isArray(answer)) throw new Error(shapeError);
  return answer as T[];
}

/** The sites of a sign-in joined for a line, or null when there are none. */
export function sitesList(sites: string[] | undefined): string | null {
  return sites && sites.length > 0 ? sites.join(", ") : null;
}

/** A session the agent has stopped on: the owner has to drive the page. */
export const needsOwner = (session: Pick<BrowserSession, "state">): boolean => session.state === "needs-owner";

/** The line under a paired device: why it could not be read, else how many sign-ins wait or are open. */
export function deviceLoginsSummary(state: DeviceLogins | undefined): { kind: "problem"; problem: LoginProblem } | { kind: "reading" } | { kind: "none" } | { kind: "open"; count: number } {
  if (state?.problem) return { kind: "problem", problem: state.problem };
  if (state === undefined) return { kind: "reading" };
  const count = state.requests.length + state.sessions.length;
  return count === 0 ? { kind: "none" } : { kind: "open", count };
}

/** The devices' sign-ins, read every few seconds, and approve or deny on each request. */
export function useBrowserLogins(client: BrowserLoginsClient, devices: BrowserDevice[]) {
  const [logins, setLogins] = useState<Record<string, DeviceLogins>>({});
  const [busy, setBusy] = useState<string | null>(null);
  // Why an approve or deny failed, kept apart from the timed read so that read does not erase it.
  const [failed, setFailed] = useState<Record<string, LoginProblem | null>>({});
  const key = devices.map((d) => d.id).join("\n");

  const read = useCallback(() => {
    const ids = key === "" ? [] : key.split("\n");
    for (const id of ids) {
      Promise.all([client.pending(id), client.sessions(id)])
        .then(([pending, sessions]) => {
          setLogins((all) => ({
            ...all,
            [id]: { requests: client.rows<BrowserRequest>(pending), sessions: client.rows<BrowserSession>(sessions), problem: null },
          }));
        })
        .catch((e: unknown) => {
          setLogins((all) => ({ ...all, [id]: { requests: [], sessions: [], problem: problemOf(e) } }));
        });
    }
  }, [client, key]);

  useEffect(() => {
    read();
    const timer = visibleInterval(read, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [read]);

  const load = useCallback(() => {
    setFailed({});
    read();
  }, [read]);

  const setProblem = (device: string, problem: LoginProblem | null) => {
    setFailed((all) => ({ ...all, [device]: problem }));
  };

  const approve = (device: string, request: BrowserRequest) => {
    setBusy(request.id);
    setProblem(device, null);
    client
      .challenge(device, request.id)
      .then((c) => {
        if (!c?.nonce) throw new MissingNonce();
        return client.approve(device, request.id, c.nonce);
      })
      .catch((e: unknown) => setProblem(device, problemOf(e)))
      .finally(() => {
        setBusy(null);
        read();
      });
  };

  const deny = (device: string, request: BrowserRequest) => {
    setBusy(request.id);
    setProblem(device, null);
    client
      .deny(device, request.id)
      .catch((e: unknown) => setProblem(device, problemOf(e)))
      .finally(() => {
        setBusy(null);
        read();
      });
  };

  const shown = Object.fromEntries(
    Object.entries(logins).map(([id, state]) => [id, { ...state, problem: failed[id] ?? state.problem }]),
  );

  return { logins: shown, busy, load, approve, deny };
}

/** The live page of one session the owner drives: frames read on a timer, and the clicks, keys, text and scrolls sent back. */
export function useLiveSession(client: BrowserLoginsClient, device: string, session: string, onDone: () => void) {
  const [frame, setFrame] = useState<BrowserFrame | null>(null);
  const [readProblem, setReadProblem] = useState<LoginProblem | null>(null);
  // Kept apart from `readProblem`: the next frame must not erase why an input or Done failed.
  const [actionProblem, setActionProblem] = useState<LoginProblem | null>(null);
  const [text, setText] = useState("");
  const [reveal, setReveal] = useState(false);
  const seq = useRef(0);
  const inFlight = useRef(false);
  const imageRef = useRef<HTMLImageElement>(null);
  const wheelDy = useRef(0);
  const wheelTimer = useRef<number | null>(null);

  useEffect(() => {
    seq.current = 0;
    const tick = () => {
      if (inFlight.current) return;
      inFlight.current = true;
      client
        .frame(device, session, seq.current)
        .then((next) => {
          setReadProblem(null);
          if (next && next.seq !== seq.current) {
            seq.current = next.seq;
            setFrame(next);
          }
        })
        .catch((e: unknown) => setReadProblem(problemOf(e)))
        .finally(() => {
          inFlight.current = false;
        });
    };
    tick();
    const timer = visibleInterval(tick, FRAME_MS);
    return () => clearVisibleInterval(timer);
  }, [client, device, session]);

  useEffect(
    () => () => {
      if (wheelTimer.current !== null) window.clearTimeout(wheelTimer.current);
    },
    [],
  );

  const send = (events: BrowserInput[]) => {
    setActionProblem(null);
    client.input(device, session, events).catch((e: unknown) => setActionProblem(problemOf(e)));
  };

  const onClick = (e: MouseEvent<HTMLImageElement>) => {
    const img = imageRef.current;
    if (!img || !frame) return;
    const box = img.getBoundingClientRect();
    if (box.width <= 0 || box.height <= 0) return;
    const x = Math.round(((e.clientX - box.left) / box.width) * frame.width);
    const y = Math.round(((e.clientY - box.top) / box.height) * frame.height);
    send([{ type: "click", x, y }]);
  };

  const onWheel = (e: WheelEvent<HTMLDivElement>) => {
    wheelDy.current += e.deltaY;
    if (wheelTimer.current !== null) return;
    wheelTimer.current = window.setTimeout(() => {
      const dy = Math.round(wheelDy.current);
      wheelDy.current = 0;
      wheelTimer.current = null;
      if (dy !== 0) send([{ type: "scroll", dy }]);
    }, WHEEL_MS);
  };

  const onFrameKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (!FORWARDED_KEYS.has(e.key)) return;
    e.preventDefault();
    send([{ type: "key", key: e.key }]);
  };

  const sendKey = (key: string) => send([{ type: "key", key }]);

  const sendText = () => {
    const typed = text;
    setText("");
    send(typed === "" ? [{ type: "key", key: "Enter" }] : [{ type: "text", text: typed }, { type: "key", key: "Enter" }]);
  };

  // The view is closed only when Done worked: otherwise its error would go with it.
  const finish = () => {
    setActionProblem(null);
    client
      .done(device, session)
      .then(() => onDone())
      .catch((e: unknown) => setActionProblem(problemOf(e)));
  };

  return {
    frame,
    problem: actionProblem ?? readProblem,
    text,
    setText,
    reveal,
    toggleReveal: () => setReveal((on) => !on),
    imageRef,
    onClick,
    onWheel,
    onFrameKey,
    sendKey,
    sendText,
    finish,
  };
}
