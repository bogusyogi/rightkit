/**
 * What the headless controllers share: a state store a view reads, the hook that binds one to a React view, and the
 * poll of a queue of waiting requests, which looks only while the window is visible.
 */
import { useEffect, useState, useSyncExternalStore } from "react";

export interface Store<S> {
  get: () => S;
  set: (patch: Partial<S>) => void;
  subscribe: (listener: () => void) => () => void;
}

export function createStore<S extends object>(initial: S): Store<S> {
  let state = initial;
  const listeners = new Set<() => void>();
  return {
    get: () => state,
    set: (patch) => {
      state = { ...state, ...patch };
      for (const listener of listeners) listener();
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => { listeners.delete(listener); };
    },
  };
}

/** A controller: its state, and `start` and `stop` for what runs while its view is mounted. */
export interface Controller<S> {
  get: () => S;
  subscribe: (listener: () => void) => () => void;
  start: () => void;
  stop: () => void;
}

/** One controller for the life of a view: built once, started on mount and stopped on unmount. */
export function useController<S, C extends Controller<S>>(create: () => C): readonly [S, C] {
  const [controller] = useState(create);
  const state = useSyncExternalStore(controller.subscribe, controller.get, controller.get);
  useEffect(() => {
    controller.start();
    return () => controller.stop();
  }, [controller]);
  return [state, controller] as const;
}

/** The timers and visibility a poll runs on; the page's own unless a test supplies others. */
export interface PollHost {
  every: (run: () => void, ms: number) => () => void;
  visible: () => boolean;
  onVisibility: (run: () => void) => () => void;
}

export const pageHost: PollHost = {
  every: (run, ms) => {
    const timer = setInterval(run, ms);
    return () => clearInterval(timer);
  },
  visible: () => typeof document === "undefined" || document.visibilityState === "visible",
  onVisibility: (run) => {
    if (typeof document === "undefined") return () => undefined;
    document.addEventListener("visibilitychange", run);
    return () => document.removeEventListener("visibilitychange", run);
  },
};

/** Reads at once, then every `ms` while the window is visible, and again as soon as it becomes visible. */
export function startVisiblePoll(load: () => void, ms: number, host: PollHost = pageHost): () => void {
  const whenVisible = () => { if (host.visible()) load(); };
  load();
  const stopTimer = host.every(whenVisible, ms);
  const stopListening = host.onVisibility(whenVisible);
  return () => { stopTimer(); stopListening(); };
}
