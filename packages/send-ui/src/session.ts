import type { SendClient } from "./client.js";
import type { SendSnapshot, TrustEntry, TrustState } from "./types.js";

export interface SendSessionSnapshot {
  snapshot: SendSnapshot | null;
  trust: TrustEntry[];
  defaultState: TrustState;
  readError: unknown;
  commandError: unknown;
  error: unknown;
}

export interface SendSession {
  getState(): SendSessionSnapshot;
  subscribe(listener: () => void): () => void;
  activate(): void;
  dispose(): void;
  setClient(client: SendClient): void;
  reload(forClient?: SendClient): Promise<void>;
  run<T>(action: (client: SendClient) => Promise<T>, forClient?: SendClient): Promise<T>;
}

const INITIAL_STATE: SendSessionSnapshot = {
  snapshot: null,
  trust: [],
  defaultState: "ask",
  readError: null,
  commandError: null,
  error: null,
};

/**
 * Coordinates snapshot/trust reloads and commands across monotonic client lifetimes and reload
 * generations so stale reads never overwrite newer snapshots, old commands never reload a replaced
 * client, and read errors clear independently of command failures.
 */
export function createSendSession(initialClient: SendClient): SendSession {
  let state: SendSessionSnapshot = INITIAL_STATE;
  const listeners = new Set<() => void>();
  let active = true;
  let activeClient = initialClient;
  let clientLifetime = 1;
  let reloadGen = 0;

  const emit = (next: SendSessionSnapshot) => {
    state = next;
    for (const listener of listeners) listener();
  };

  const withErrors = (
    base: Pick<SendSessionSnapshot, "snapshot" | "trust" | "defaultState">,
    readError: unknown,
    commandError: unknown,
  ): SendSessionSnapshot => ({
    ...base,
    readError,
    commandError,
    error: commandError ?? readError,
  });

  const activate = () => {
    active = true;
    clientLifetime += 1;
    reloadGen += 1;
  };

  const dispose = () => {
    active = false;
    clientLifetime += 1;
    reloadGen += 1;
  };

  const setClient = (nextClient: SendClient) => {
    if (nextClient === activeClient) return;
    activeClient = nextClient;
    clientLifetime += 1;
    reloadGen += 1;
    emit(INITIAL_STATE);
  };

  const reload = async (forClient: SendClient = activeClient): Promise<void> => {
    if (!active || forClient !== activeClient) return;
    const lifetime = clientLifetime;
    const gen = ++reloadGen;
    try {
      const [next, list, fallback] = await Promise.all([
        forClient.snapshot(),
        forClient.trustList(),
        forClient.trustDefault(),
      ]);
      if (!active || forClient !== activeClient || lifetime !== clientLifetime || gen !== reloadGen) {
        return;
      }
      emit(withErrors({ snapshot: next, trust: list, defaultState: fallback }, null, state.commandError));
    } catch (failure) {
      if (!active || forClient !== activeClient || lifetime !== clientLifetime || gen !== reloadGen) {
        return;
      }
      emit(withErrors(state, failure, state.commandError));
    }
  };

  const run = async <T,>(
    action: (client: SendClient) => Promise<T>,
    forClient: SendClient = activeClient,
  ): Promise<T> => {
    const lifetime = clientLifetime;
    try {
      const result = await action(forClient);
      if (active && forClient === activeClient && lifetime === clientLifetime) {
        if (state.commandError !== null) {
          emit(withErrors(state, state.readError, null));
        }
        await reload(forClient);
      }
      return result;
    } catch (failure) {
      if (active && forClient === activeClient && lifetime === clientLifetime) {
        emit(withErrors(state, state.readError, failure));
      }
      throw failure;
    }
  };

  return {
    getState: () => state,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    activate,
    dispose,
    setClient,
    reload,
    run,
  };
}
