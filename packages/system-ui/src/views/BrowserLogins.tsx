// Sign-ins a paired computer's agent is waiting for: approve or deny each request, and drive the page yourself while
// a session needs the owner. The host owns the commands and every word.
import { Fragment, useCallback, useEffect, useRef, useState, type KeyboardEvent, type MouseEvent, type WheelEvent } from "react";
import { Button, Input } from "@rightkit/react-shell/react";
import { errText, SettingRow, SettingsGroup, SettingsItem } from "@rightkit/settings-ui/core";
import { clearVisibleInterval, visibleInterval } from "../visible.js";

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

export interface BrowserLoginsLabels {
  agent: string;
  agentUsingSession: (state: string) => string;
  approve: string;
  backspaceKey: string;
  deny: string;
  done: string;
  hide: string;
  liveViewLabel: string;
  needsYou: string;
  noApprovalNonce: string;
  noPairedDescription: string;
  noPairedLabel: string;
  noSignIns: string;
  pageLabel: string;
  readingSignIns: string;
  refresh: string;
  show: string;
  signInPage: string;
  signInsDescription: string;
  signInsLabel: string;
  site: string;
  siteForChat: (sites: string, chat: string) => string;
  tabKey: string;
  textForPage: string;
  title: string;
  typeHere: string;
  waitingFirstPicture: string;
  waitingOrOpen: (count: number) => string;
}

export interface BrowserLoginsClassNames {
  group?: string;
  rows?: string;
  row?: string;
  stack?: string;
  note?: string;
  text?: string;
  sub?: string;
  line?: string;
  control?: string;
  input?: string;
  error?: string;
}

const REFRESH_MS = 5000;
const FRAME_MS = 250;
const WHEEL_MS = 120;

export interface BrowserDevice {
  id: string;
  name: string;
}

interface DeviceLogins {
  requests: BrowserRequest[];
  sessions: BrowserSession[];
  problem: string | null;
}

const sitesText = (sites: string[] | undefined, t: BrowserLoginsLabels): string => (sites && sites.length > 0 ? sites.join(", ") : t.site);

const FORWARDED_KEYS = new Set(["Tab", "Backspace", "Enter"]);

function LiveSession({ device, session, onDone, client, labels: t, c }: { device: string; session: string; onDone: () => void; client: BrowserLoginsClient; labels: BrowserLoginsLabels; c: BrowserLoginsClassNames }) {
  const [frame, setFrame] = useState<BrowserFrame | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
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
          setProblem(null);
          if (next && next.seq !== seq.current) {
            seq.current = next.seq;
            setFrame(next);
          }
        })
        .catch((e: unknown) => setProblem(errText(e)))
        .finally(() => {
          inFlight.current = false;
        });
    };
    tick();
    const timer = visibleInterval(tick, FRAME_MS);
    return () => clearVisibleInterval(timer);
  }, [device, session]);

  useEffect(() => () => {
    if (wheelTimer.current !== null) window.clearTimeout(wheelTimer.current);
  }, []);

  const send = (events: BrowserInput[]) => {
    client.input(device, session, events).catch((e: unknown) => setProblem(errText(e)));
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

  const sendText = () => {
    const typed = text;
    setText("");
    send(typed === "" ? [{ type: "key", key: "Enter" }] : [{ type: "text", text: typed }, { type: "key", key: "Enter" }]);
  };

  const finish = () => {
    client
      .done(device, session)
      .catch((e: unknown) => setProblem(errText(e)))
      .finally(onDone);
  };

  return (
    <div className={c.stack} aria-label={t.liveViewLabel}>
      <div className={c.sub}>{frame ? [frame.title, frame.url].filter(Boolean).join(" · ") : t.waitingFirstPicture}</div>
      <div
        tabIndex={0}
        role="application"
        aria-label={t.pageLabel}
        onKeyDown={onFrameKey}
        onWheel={onWheel}
        style={{ width: "100%", outline: "none" }}
      >
        {frame && (
          <img
            ref={imageRef}
            alt={t.signInPage}
            src={`data:image/jpeg;base64,${frame.jpeg_b64}`}
            onClick={onClick}
            draggable={false}
            style={{ display: "block", width: "100%", height: "auto", cursor: "pointer", borderRadius: 6 }}
          />
        )}
      </div>
      {problem !== null && <div className={c.sub} role="status">{problem}</div>}
      <div className={c.line}>
        <Input className={c.input} aria-label={t.textForPage} placeholder={t.typeHere}
          type={reveal ? "text" : "password"} autoComplete="off" autoCorrect="off" autoCapitalize="off" spellCheck={false}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); sendText(); } }} />
        <Button size="sm" variant="secondary" aria-pressed={reveal} onClick={() => setReveal((on) => !on)}>{reveal ? t.hide : t.show}</Button>
        <Button size="sm" variant="secondary" onClick={() => send([{ type: "key", key: "Tab" }])}>{t.tabKey}</Button>
        <Button size="sm" variant="secondary" onClick={() => send([{ type: "key", key: "Backspace" }])}>{t.backspaceKey}</Button>
        <Button size="sm" variant="primary" onClick={finish}>{t.done}</Button>
      </div>
    </div>
  );
}

export function BrowserLoginsView({ devices, client, labels: t, classNames: c = {} }: {
  devices: BrowserDevice[];
  client: BrowserLoginsClient;
  labels: BrowserLoginsLabels;
  classNames?: BrowserLoginsClassNames;
}) {
  const [logins, setLogins] = useState<Record<string, DeviceLogins>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const key = devices.map((d) => d.id).join("\n");

  const load = useCallback(() => {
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
          setLogins((all) => ({ ...all, [id]: { requests: [], sessions: [], problem: errText(e) } }));
        });
    }
  }, [key, t]);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  const approve = (device: string, request: BrowserRequest) => {
    setBusy(request.id);
    client
      .challenge(device, request.id)
      .then((c) => {
        if (!c?.nonce) throw new Error(t.noApprovalNonce);
        return client.approve(device, request.id, c.nonce);
      })
      .catch((e: unknown) => {
        setLogins((all) => ({ ...all, [device]: { ...(all[device] ?? { requests: [], sessions: [] }), problem: errText(e) } }));
      })
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  const deny = (device: string, request: BrowserRequest) => {
    setBusy(request.id);
    client
      .deny(device, request.id)
      .catch((e: unknown) => {
        setLogins((all) => ({ ...all, [device]: { ...(all[device] ?? { requests: [], sessions: [] }), problem: errText(e) } }));
      })
      .finally(() => {
        setBusy(null);
        load();
      });
  };

  return (
    <SettingsGroup headingLevel={2} className={c.group} rowsClassName={c.rows} title={t.title}>
      <SettingRow className={c.row} label={t.signInsLabel}
        description={t.signInsDescription}>
        <Button size="sm" variant="ghost" onClick={load}>{t.refresh}</Button>
      </SettingRow>
      {devices.length === 0 && (
        <SettingRow className={c.row} label={t.noPairedLabel} description={t.noPairedDescription}>{null}</SettingRow>
      )}
      {devices.map((device) => {
        const state = logins[device.id];
        const count = (state?.requests.length ?? 0) + (state?.sessions.length ?? 0);
        return (
          <Fragment key={device.id}>
            <SettingRow className={c.row} label={device.name}
              description={state?.problem ? state.problem : state === undefined ? t.readingSignIns : count === 0 ? t.noSignIns : t.waitingOrOpen(count)}>
              {null}
            </SettingRow>
            {state?.requests.map((request) => (
              <SettingsItem key={request.id} text={t.siteForChat(sitesText(request.sites, t), request.chat || t.agent)} className={c.stack}>
                <div className={c.text}>
                  <strong>{t.siteForChat(sitesText(request.sites, t), request.chat || t.agent)}</strong>
                  {request.reason && <div className={c.sub}>{request.reason}</div>}
                </div>
                <div className={c.control}>
                  <Button size="sm" variant="primary" disabled={busy !== null} onClick={() => approve(device.id, request)}>{t.approve}</Button>
                  <Button size="sm" variant="secondary" disabled={busy !== null} onClick={() => deny(device.id, request)}>{t.deny}</Button>
                </div>
              </SettingsItem>
            ))}
            {state?.sessions.map((session) => {
              const owner = session.state === "needs-owner";
              return (
                <SettingsItem key={session.session} text={`${sitesText(session.sites, t)} ${session.state}`} className={c.stack}>
                  <div className={c.text}>
                    <strong>{t.siteForChat(sitesText(session.sites, t), session.chat || t.agent)}</strong>
                    <span className={c.sub}>
                      {owner ? t.needsYou : t.agentUsingSession(session.state)}
                    </span>
                  </div>
                  {owner && (
                    <LiveSession client={client} labels={t} c={c} device={device.id} session={session.session} onDone={load} />
                  )}
                </SettingsItem>
              );
            })}
          </Fragment>
        );
      })}
    </SettingsGroup>
  );
}
