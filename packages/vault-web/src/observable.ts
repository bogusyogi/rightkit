// The state holder the headless controllers share: a snapshot and a change subscription, in the shape a UI binding expects
// (`useSyncExternalStore` in React). The snapshot is the same object until something changes.

export interface Observable<S> {
  readonly getState: () => S;
  /** Returns the unsubscribe function. */
  readonly subscribe: (listener: () => void) => () => void;
}

export interface Store<S> extends Observable<S> {
  set(patch: Partial<S>): void;
}

export function createStore<S extends object>(initial: S): Store<S> {
  let state = initial;
  const listeners = new Set<() => void>();
  return {
    getState: () => state,
    subscribe(listener) {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    set(patch) {
      state = { ...state, ...patch };
      for (const l of listeners) l();
    },
  };
}
