/** The smallest observable state a controller needs: what `useSyncExternalStore` reads. Not part of the package's API. */
export function createStore<S extends object>(initial: S) {
  let state = initial;
  const listeners = new Set<() => void>();
  return {
    getState: (): S => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
    set: (patch: Partial<S>): void => {
      state = { ...state, ...patch };
      for (const listener of listeners) listener();
    },
  };
}
