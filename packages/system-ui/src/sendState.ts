// Sending text or files to one of the owner's nearby devices, and following that send. The host owns the share state,
// the file picker and the send command; the screen owns the words, the markup and the classes.
import { useState, type Dispatch, type SetStateAction } from "react";

export interface SendShare {
  running: boolean;
  error: string | null;
  devices: { fingerprint: string; alias: string }[];
  transfers?: SendTransfer[];
  sendRequests?: Record<string, string>;
  notice?: { id: number; text: string } | null;
}

export interface SendTransfer {
  id: string;
  state: string;
  error?: string | null;
}

export interface SendState {
  devices: { fingerprint: string; alias: string }[];
  /** The fingerprint the radio button chose. */
  to: string;
  setTo: Dispatch<SetStateAction<string>>;
  /** The chosen device, or empty when the choice is no longer listed. */
  target: string;
  text: string;
  setText: Dispatch<SetStateAction<string>>;
  files: string[];
  removeFile: (file: string) => void;
  ready: boolean;
  running: boolean;
  busy: boolean;
  error: string | null;
  sentId: string | null;
  /** The transfer this send made, once the host lists it. */
  sent: SendTransfer | undefined;
  /** The host's notice about this send, shown until the transfer is listed. */
  notice: string | null;
  chooseFiles: () => Promise<void>;
  sendNow: () => Promise<void>;
}

/** The send screen's state: the devices and transfers the host reports, the choice of device, text and files, and the send. */
export function useSendShare({ share, pickFiles, send, sendFailed }: {
  share: SendShare | null;
  pickFiles: () => Promise<string[] | null | undefined>;
  send: (to: string, paths: string[], text: string | null, requestId: string) => Promise<string>;
  /** The words a failure falls back to. */
  sendFailed: string;
}): SendState {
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

  async function chooseFiles() {
    setError(null);
    try {
      const picked = await pickFiles();
      if (!picked || picked.length === 0) return;
      setFiles((current) => [...current, ...picked.filter((file, index) => !current.includes(file) && picked.indexOf(file) === index)]);
      setSentId(null);
    } catch (e) {
      setError(typeof e === "string" ? e : sendFailed);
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
      setError(typeof e === "string" && e.trim() ? e : sendFailed);
    } finally {
      setBusy(false);
    }
  }

  return {
    devices,
    to,
    setTo,
    target,
    text,
    setText,
    files,
    removeFile: (file: string) => setFiles((current) => current.filter((item) => item !== file)),
    ready,
    running,
    busy,
    error,
    sentId,
    sent,
    notice,
    chooseFiles,
    sendNow,
  };
}
