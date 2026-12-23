// Sending text or files to one of the owner's nearby devices, and following that send. The host owns the share state,
// the commands, the page parts, words and classes.
import { useId, useState, type ComponentType, type ReactNode } from "react";
import { Button } from "@rightkit/react-shell/react";

export interface SendShare {
  running: boolean;
  error: string | null;
  devices: { fingerprint: string; alias: string }[];
  transfers?: { id: string; state: string; error?: string | null }[];
  sendRequests?: Record<string, string>;
  notice?: { id: number; text: string } | null;
}

export interface PageParts {
  Page: ComponentType<{ title: string; intro?: string; children: ReactNode }>;
  Card: ComponentType<{ title?: string; children: ReactNode }>;
  Row: ComponentType<{ label: string; note?: string; children?: ReactNode }>;
  Links: ComponentType<{ items: { id: string; label: string }[]; onNavigate: (id: string) => void }>;
}

export interface SendLabels {
  openDevices: string;
  openGeneral: string;
  sendAction: string;
  sendCancelled: string;
  sendChecking: string;
  sendChooseFiles: string;
  sendFailed: string;
  sendIntro: string;
  sendNoDevices: string;
  sendNoFiles: string;
  sendNotRunning: string;
  sendRemove: string;
  sendSending: string;
  sendSent: string;
  sendStarted: string;
  sendText: string;
  sendTextPlaceholder: string;
  sendTitle: string;
  sendTo: string;
  sendWhat: string;
}

export interface SendClassNames {
  secondary?: string;
  list?: string;
}

export function SendView({ share, pickFiles, send, parts, labels: t, classNames: c = {}, onNavigate }: {
  share: SendShare | null;
  pickFiles: () => Promise<string[] | null | undefined>;
  send: (to: string, paths: string[], text: string | null, requestId: string) => Promise<string>;
  parts: PageParts;
  labels: SendLabels;
  classNames?: SendClassNames;
  onNavigate: (section: string) => void;
}) {
  const { Page, Card, Links } = parts;
  const radioName = useId();
  const textId = useId();
  const [to, setTo] = useState("");
  const [text, setText] = useState("");
  const [files, setFiles] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sentId, setSentId] = useState<string | null>(null);
  const [request, setRequest] = useState({ id: "", noticeBefore: 0 });
  const devices = share?.devices ?? [];
  const target = devices.some((device) => device.fingerprint === to) ? to : "";
  const ready = target !== "" && (files.length > 0 || text.trim() !== "");
  const running = share?.running === true;
  const currentId = share?.sendRequests?.[request.id] ?? sentId;
  const sent = share?.transfers?.find((item) => item.id === currentId);
  const notice = share?.notice && share.notice.id > request.noticeBefore ? share.notice.text : null;
  const sentLine = sent === undefined ? notice ?? t.sendStarted
    : sent.state === "done" ? t.sendSent
    : sent.state === "cancelled" ? t.sendCancelled
    : sent.state === "failed" ? sent.error || t.sendFailed
    : t.sendSending;

  async function chooseFiles() {
    setError(null);
    try {
      const picked = await pickFiles();
      if (!picked || picked.length === 0) return;
      setFiles((current) => [...current, ...picked.filter((file, index) => !current.includes(file) && picked.indexOf(file) === index)]);
      setSentId(null);
    } catch (e) {
      setError(typeof e === "string" ? e : t.sendFailed);
    }
  }

  async function sendNow() {
    if (!ready || busy) return;
    setBusy(true);
    setError(null);
    setSentId(null);
    try {
      const requestId = crypto.randomUUID();
      setRequest({ id: requestId, noticeBefore: share?.notice?.id ?? 0 });
      const id = await send(target, files, text.trim() || null, requestId);
      setText("");
      setFiles([]);
      setSentId(id);
    } catch (e) {
      setError(typeof e === "string" && e.trim() ? e : t.sendFailed);
    } finally {
      setBusy(false);
    }
  }

  return <Page title={t.sendTitle} intro={t.sendIntro}>
    {share === null && <p className={c.secondary} role="status">{t.sendChecking}</p>}
    {share !== null && !running && <Card>
      <p>{share.error || t.sendNotRunning}</p>
      {!share.error && <Links onNavigate={onNavigate} items={[{ id: "general", label: t.openGeneral }]} />}
    </Card>}
    {running && devices.length === 0 && <Card><p>{t.sendNoDevices}</p></Card>}
    {running && devices.length > 0 && <>
      <Card title={t.sendTo}>
        <div role="radiogroup" aria-label={t.sendTo}>
          {devices.map((device) => <label key={device.fingerprint}>
            <input type="radio" name={radioName} value={device.fingerprint} checked={target === device.fingerprint} onChange={() => setTo(device.fingerprint)} />
            <span>{device.alias}</span>
          </label>)}
        </div>
      </Card>
      <Card title={t.sendWhat}>
        <label htmlFor={textId}>{t.sendText}</label>
        <textarea id={textId} value={text} onChange={(event) => setText(event.target.value)} placeholder={t.sendTextPlaceholder} rows={3} />
        <div>
          <Button size="sm" variant="secondary" onClick={() => void chooseFiles()}>{t.sendChooseFiles}</Button>
        </div>
        {files.length === 0 ? <p className={c.secondary}>{t.sendNoFiles}</p> : <ul className={c.list}>
          {files.map((file) => <li key={file}>
            <span>{file}</span>
            <Button size="sm" variant="ghost" onClick={() => setFiles((current) => current.filter((item) => item !== file))}>{t.sendRemove}</Button>
          </li>)}
        </ul>}
        <Button disabled={!ready || busy} onClick={() => void sendNow()}>{busy ? t.sendSending : t.sendAction}</Button>
      </Card>
    </>}
    {error && <p role="alert">{error}</p>}
    {sentId !== null && <p role="status">{sentLine}</p>}
    <Links onNavigate={onNavigate} items={[{ id: "devices", label: t.openDevices }]} />
  </Page>;
}
