// The always-on computer: which paired computer plays that part, marking a Linux one, and stopping one behind the PIN.
// The host owns the commands, page parts, words and classes.
import { useCallback, useEffect, useState, type ReactNode } from "react";
import { Button } from "@rightkit/react-shell/react";
import { clearVisibleInterval, visibleInterval } from "../visible.js";
import type { PageParts } from "./Send.js";

export interface AlwaysOnDevice {
  deviceId: string;
  name: string;
  platform: string;
  state: string;
  role?: string;
  linkUp: boolean | null;
}

export interface AlwaysOnClient {
  list(): Promise<{ devices: AlwaysOnDevice[] }>;
  setRole(deviceId: string, role: "server" | "computer", pin?: string): Promise<unknown>;
}

export interface AlwaysOnLabels {
  alwaysOnChoose: string;
  alwaysOnCloud: string;
  alwaysOnCloudNote: string;
  alwaysOnDisk: string;
  alwaysOnIntro: string;
  alwaysOnLinux: string;
  alwaysOnMark: string;
  alwaysOnMarkNote: string;
  alwaysOnMarked: string;
  alwaysOnNeeds: string;
  alwaysOnNetwork: string;
  alwaysOnNone: string;
  alwaysOnOffline: string;
  alwaysOnOnline: string;
  alwaysOnOwn: string;
  alwaysOnOwnNote: string;
  alwaysOnPair: string;
  alwaysOnPairNote: string;
  alwaysOnPaired: string;
  alwaysOnPin: string;
  alwaysOnPinNote: string;
  alwaysOnProcess: string;
  alwaysOnReadFailed: string;
  alwaysOnReading: string;
  alwaysOnStatus: string;
  alwaysOnStop: string;
  alwaysOnTitle: string;
  alwaysOnUnknown: string;
  alwaysOnUse: string;
  openDevices: string;
}

export interface AlwaysOnClassNames {
  secondary?: string;
  steps?: string;
}

const SERVER_REFRESH_MS = 5_000;

export function AlwaysOnView({ client, parts, labels: t, classNames: c = {}, onNavigate, footer }: {
  client: AlwaysOnClient;
  parts: PageParts;
  labels: AlwaysOnLabels;
  classNames?: AlwaysOnClassNames;
  onNavigate: (section: string) => void;
  /** Shown after the cards. */
  footer?: ReactNode;
}) {
  const { Page, Card, Row, Links } = parts;
  const [devices, setDevices] = useState<AlwaysOnDevice[] | null>(null);
  const [readError, setReadError] = useState<string | null>(null);
  const [changeError, setChangeError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [pin, setPin] = useState("");

  const load = useCallback(() => {
    client.list()
      .then((result) => {
        setDevices(result.devices.filter((device) => device.state === "active"));
        setReadError(null);
      })
      .catch((e: unknown) => {
        setDevices(null);
        setReadError(String(e));
      });
  }, [client]);

  useEffect(() => {
    load();
    const timer = visibleInterval(load, SERVER_REFRESH_MS);
    return () => clearVisibleInterval(timer);
  }, [load]);

  const setRole = (deviceId: string, role: "server" | "computer") => {
    const typed = pin;
    setPin("");
    setBusy(true);
    setChangeError(null);
    client.setRole(deviceId, role, typed || undefined)
      .catch((e: unknown) => setChangeError(String(e)))
      .finally(() => {
        setBusy(false);
        load();
      });
  };

  const servers = (devices ?? []).filter((device) => device.role === "server");
  const candidates = (devices ?? []).filter((device) => device.role !== "server" && device.platform.toLowerCase() === "linux");
  const paired = servers.length + candidates.length > 0;
  const link = (up: boolean | null) => up === null ? t.alwaysOnUnknown : up ? t.alwaysOnOnline : t.alwaysOnOffline;

  return <Page title={t.alwaysOnTitle} intro={t.alwaysOnIntro}>
    <Card title={t.alwaysOnStatus}>
      {readError !== null && <p role="alert">{t.alwaysOnReadFailed} {readError}</p>}
      {devices === null && readError === null && <p role="status">{t.alwaysOnReading}</p>}
      {devices !== null && servers.length === 0 && <p className={c.secondary}>{t.alwaysOnNone}</p>}
      {servers.map((device) => <Row key={device.deviceId} label={device.name} note={link(device.linkUp)}>
        <Button size="sm" variant="ghost" disabled={busy || !pin} onClick={() => setRole(device.deviceId, "computer")}>{t.alwaysOnStop}</Button>
      </Row>)}
      {servers.length > 0 && <Row label={t.alwaysOnPin} note={t.alwaysOnPinNote}>
        <input type="password" value={pin} maxLength={64} aria-label={t.alwaysOnPin} onChange={(event) => setPin(event.target.value)} />
      </Row>}
      {changeError !== null && <p role="alert">{changeError}</p>}
    </Card>
    <Card title={t.alwaysOnChoose}>
      <Row label={t.alwaysOnOwn} note={t.alwaysOnOwnNote} />
      <Row label={t.alwaysOnCloud} note={t.alwaysOnCloudNote} />
    </Card>
    <Card title={t.alwaysOnNeeds}>
      <ul className={c.steps}>
        <li>{t.alwaysOnLinux}</li>
        <li>{t.alwaysOnProcess}</li>
        <li>{t.alwaysOnDisk}</li>
        <li>{t.alwaysOnNetwork}</li>
      </ul>
    </Card>
    <Card title={t.alwaysOnPair}>
      <p>{paired ? t.alwaysOnPaired : t.alwaysOnPairNote}</p>
      <Links onNavigate={onNavigate} items={[{ id: "devices", label: t.openDevices }]} />
    </Card>
    <Card title={t.alwaysOnMark}>
      {candidates.length === 0 && <p className={c.secondary}>{servers.length > 0 ? t.alwaysOnMarked : t.alwaysOnMarkNote}</p>}
      {candidates.map((device) => <Row key={device.deviceId} label={device.name} note={link(device.linkUp)}>
        <Button size="sm" variant="secondary" disabled={busy} onClick={() => setRole(device.deviceId, "server")}>{t.alwaysOnUse}</Button>
      </Row>)}
    </Card>
    {footer}
  </Page>;
}
