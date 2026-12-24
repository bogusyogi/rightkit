// A sync key shared between a person's computers: make it, ask another computer for it, approve a computer that asks, and
// revoke one. Every check is the host command's; this only carries the typed code to it. The wording is the host's.
import { useCallback, useEffect, useRef, useState } from "react";
import { codedErrorText, errText, hasErrorCode } from "./errors.js";

export interface KeyRequest {
  label: string | null;
  device: string;
  code: string;
}

export type KeySyncNotice = "keyMade" | "keyHeld" | "notTyped" | "approved" | "revoked" | "revokeNoAnswer";

export interface DeviceKeySyncStatus {
  enabled: boolean;
  backend: string;
  built: string[];
  keyEnrolled: boolean;
  lastPassMs: number;
  families: { family: string; outcome: string }[];
  lease: { state: "holding" | "other"; epoch: number; holder?: string } | null;
  consent: { family: string; from: string; to: string }[];
  lastError: string | null;
}

/** What the host answers a revoke with. */
export interface KeyRevokeAnswer {
  /** The computer was told to erase. */
  notified: boolean;
  /** False when no notice could be saved for it to read later. */
  published?: boolean;
  /** It holds keys from before notices were saved. */
  olderKeysMissing?: boolean;
}

/** Why a revoked computer was never told to erase; null when it was told or will read a saved notice. */
export type RevokeUntold = "olderKeys" | "notSaved" | null;

export const revokeUntold = (answer: KeyRevokeAnswer): RevokeUntold =>
  answer.notified || answer.published !== false ? null : answer.olderKeysMissing ? "olderKeys" : "notSaved";

/** The devices that can hold a sync key: every one but a phone. */
export const keyComputers = <D extends { platform: string }>(devices: readonly D[]): D[] =>
  devices.filter((d) => d.platform !== "ios" && d.platform !== "android");

export interface DeviceKeySyncClient<S, D> {
  status(): Promise<S>;
  /** The computers that can hold or receive the key. */
  peers(): Promise<D[]>;
  consent(family: string, to: string): Promise<unknown>;
  createKey(): Promise<unknown>;
  /** `sync.key.create` with `replace: true`: a new key for an account whose old one is lost. Without it no replacement is made. */
  replaceKey?(): Promise<unknown>;
  requestKey(device: string): Promise<{ code: string }>;
  acceptKey(typedCode: string): Promise<{ installed?: boolean; pending?: boolean }>;
  showRequest(): Promise<KeyRequest>;
  approveKey(typedCode: string): Promise<unknown>;
  revoke(device: string): Promise<KeyRevokeAnswer>;
}

/** A lost key is replaced only where another computer holds it and this one does not. */
export const offersKeyReplace = (keyElsewhere: boolean, status: { keyEnrolled: boolean } | null): boolean =>
  keyElsewhere && status?.keyEnrolled === false;

export function useDeviceKeySync<S, D>(client: DeviceKeySyncClient<S, D>) {
  const latest = useRef(client);
  latest.current = client;
  const [status, setStatus] = useState<S | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<KeySyncNotice | null>(null);
  const [untold, setUntold] = useState<RevokeUntold>(null);
  const [devices, setDevices] = useState<D[]>([]);
  const [device, setDevice] = useState("");
  const [myCode, setMyCode] = useState<string | null>(null);
  const [typed, setTyped] = useState("");
  const [asking, setAsking] = useState<KeyRequest | null>(null);
  const [busy, setBusy] = useState(false);
  // True once `createKey` was refused because another computer made the key.
  const [keyElsewhere, setKeyElsewhere] = useState(false);
  const replacing = useRef(false);

  const load = useCallback(async () => {
    try {
      setStatus(await latest.current.status());
      // The account or the key may have changed since the refusal.
      setKeyElsewhere(false);
      setError(null);
    } catch (reason) {
      setError(errText(reason));
    }
  }, []);

  useEffect(() => {
    void load();
    latest.current.peers().then(setDevices).catch(() => {});
  }, [load]);

  const run = useCallback(async <T,>(work: () => Promise<T>, done: (value: T) => void) => {
    setBusy(true);
    try {
      done(await work());
      setError(null);
    } catch (reason) {
      setError(errText(reason));
    } finally {
      setBusy(false);
    }
  }, []);

  const keyMade = () => {
    setKeyElsewhere(false);
    setNotice("keyMade");
    void load();
  };

  return {
    untold,
    status,
    error,
    notice,
    devices,
    device,
    setDevice,
    myCode,
    typed,
    setTyped,
    asking,
    busy,
    load,
    consent: (family: string, to: string) => void run(() => latest.current.consent(family, to), () => void load()),
    /** Offer `replaceKey` only while this is true, behind a confirmation. */
    keyElsewhere,
    createKey: () =>
      void run(
        () =>
          latest.current.createKey().catch((reason: unknown) => {
            if (!hasErrorCode(reason, "sync_key_elsewhere")) throw reason;
            setKeyElsewhere(true);
            throw codedErrorText(reason, errText(reason));
          }),
        keyMade,
      ),
    /** Call it only after the owner confirmed that the old key is lost. Does nothing unless `keyElsewhere`. */
    replaceKey: () => {
      const host = latest.current;
      if (!keyElsewhere || !host.replaceKey || replacing.current) return;
      replacing.current = true;
      void run(async () => {
        try {
          await host.replaceKey?.();
        } finally {
          replacing.current = false;
        }
      }, keyMade);
    },
    requestKey: () => void run(() => latest.current.requestKey(device), (r) => setMyCode(r.code)),
    acceptKey: () =>
      void run(
        () => latest.current.acceptKey(typed),
        (r) => {
          setNotice(r.installed ? "keyHeld" : "notTyped");
          if (r.installed) {
            setMyCode(null);
            setTyped("");
            void load();
          }
        },
      ),
    showRequest: () => void run(() => latest.current.showRequest(), setAsking),
    approveKey: () =>
      void run(
        () => latest.current.approveKey(typed),
        () => {
          setNotice("approved");
          setAsking(null);
          setTyped("");
        },
      ),
    revoke: () =>
      void run(
        () => latest.current.revoke(device),
        (r) => {
          setNotice(r.notified ? "revoked" : "revokeNoAnswer");
          setUntold(revokeUntold(r));
          void load();
        },
      ),
  };
}
