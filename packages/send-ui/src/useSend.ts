import { useCallback, useEffect, useRef, useSyncExternalStore } from "react";
import type { SendClient } from "./client.js";
import { createSendSession, type SendSession } from "./session.js";
import type { SendSnapshot, TrustEntry, TrustState } from "./types.js";

export interface UseSendOptions {
  /**
   * Called to hear that the service changed (the host forwards the crate's `Event` callback to the
   * webview, for example as a Tauri event). Returns the unsubscribe function. Without it the hook
   * polls every `pollMs`.
   */
  subscribe?: (onChange: () => void) => () => void;
  /** Poll period when no `subscribe` is given. Default 2000. */
  pollMs?: number;
}

export interface SendState {
  snapshot: SendSnapshot | null;
  trust: TrustEntry[];
  defaultState: TrustState;
  /** The last command or read failure, as the value it threw. */
  error: unknown;
  /** Runs a command, then reloads. Failures land in `error` and are rethrown. */
  run: <T>(action: (client: SendClient) => Promise<T>) => Promise<T>;
  reload: () => Promise<void>;
}

/** Keeps the snapshot and the trust list current and runs commands against them. */
export function useSend(client: SendClient, options: UseSendOptions = {}): SendState {
  const { subscribe, pollMs = 2000 } = options;
  const sessionRef = useRef<SendSession | null>(null);
  if (!sessionRef.current) {
    sessionRef.current = createSendSession(client);
  }
  const session = sessionRef.current;

  const state = useSyncExternalStore(session.subscribe, session.getState, session.getState);

  useEffect(() => {
    session.activate();
    return () => {
      session.dispose();
    };
  }, [session]);

  useEffect(() => {
    session.setClient(client);
  }, [session, client]);

  const reload = useCallback(() => session.reload(client), [session, client]);

  useEffect(() => {
    void reload();
    let stop: () => void;
    if (subscribe) {
      stop = subscribe(() => void reload());
    } else {
      const timer = setInterval(() => void reload(), pollMs);
      stop = () => clearInterval(timer);
    }
    return () => {
      stop();
    };
  }, [reload, subscribe, pollMs]);

  const run = useCallback(
    <T,>(action: (client: SendClient) => Promise<T>): Promise<T> => session.run(action, client),
    [session, client],
  );

  return {
    snapshot: state.snapshot,
    trust: state.trust,
    defaultState: state.defaultState,
    error: state.error,
    run,
    reload,
  };
}
