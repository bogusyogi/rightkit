// The always-on computer: which paired computers are servers, which Linux computer could be one, reading them as the
// host lists them, and changing a computer's part behind the PIN. The host owns the device client; the screen owns the
// words, the markup and the classes.
import { useCallback, useEffect, useState, type Dispatch, type SetStateAction } from "react";
import { clearVisibleInterval, visibleInterval } from "./visible.js";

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

const SERVER_REFRESH_MS = 5_000;

export interface AlwaysOnState {
  /** The active devices, or null until the first read. */
  devices: AlwaysOnDevice[] | null;
  readError: string | null;
  changeError: string | null;
  busy: boolean;
  pin: string;
  setPin: Dispatch<SetStateAction<string>>;
  /** The computers playing the always-on part. */
  servers: AlwaysOnDevice[];
  /** The Linux computers that are not yet the always-on part. */
  candidates: AlwaysOnDevice[];
  paired: boolean;
  /** A server's part can be taken away only with the PIN typed. */
  canStop: boolean;
  setRole: (deviceId: string, role: "server" | "computer") => void;
}

/** The always-on computer's state: the devices read on an interval, and changing a device's part with the typed PIN. */
export function useAlwaysOn({ client }: { client: AlwaysOnClient }): AlwaysOnState {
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

  return {
    devices,
    readError,
    changeError,
    busy,
    pin,
    setPin,
    servers,
    candidates,
    paired: servers.length + candidates.length > 0,
    canStop: !busy && pin !== "",
    setRole,
  };
}
