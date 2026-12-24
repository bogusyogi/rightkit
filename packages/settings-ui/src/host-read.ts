// A host command's reply held for a page, and a host action with its busy flag and error. The commands, the schedule and the
// wording are the host's. Imports only `react`.
import { useCallback, useEffect, useRef, useState } from "react";

export interface UseHostReadOptions {
  /** Text of a rejection. */
  describe?: (reason: unknown) => string;
  /**
   * Given, the reply is read at once and then whenever the host's schedule calls `run`; returns what stops it. Keep the
   * function stable (module level): a new one restarts the schedule.
   */
  every?: (run: () => void) => () => void;
  /** Read once when the page opens. */
  onOpen?: boolean;
}

/** `load` reads now. A failed read keeps the last reply and reports the error; a good one clears it. */
export function useHostRead<T>(read: () => Promise<T>, options: UseHostReadOptions = {}) {
  const latest = useRef({ read, describe: options.describe ?? String });
  latest.current = { read, describe: options.describe ?? String };
  const [value, setValue] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const load = useCallback(async () => {
    setLoading(true);
    try {
      setValue(await latest.current.read());
      setError(null);
    } catch (reason) {
      setError(latest.current.describe(reason));
    } finally {
      setLoading(false);
    }
  }, []);
  const every = options.every;
  const onOpen = options.onOpen === true;
  useEffect(() => {
    if (onOpen) void load();
  }, [onOpen, load]);
  useEffect(() => {
    if (!every) return;
    void load();
    return every(() => void load());
  }, [every, load]);
  return { value, setValue, error, setError, loading, load };
}

/** One host action at a time: `run` marks it busy, hands the reply to `done` (awaited) and reports a rejection. */
export function useHostAction(describe: (reason: unknown) => string = String) {
  const latest = useRef(describe);
  latest.current = describe;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const run = useCallback(async <T,>(work: () => Promise<T>, done?: (value: T) => unknown) => {
    setBusy(true);
    try {
      const value = await work();
      setError(null);
      await done?.(value);
    } catch (reason) {
      setError(latest.current(reason));
    } finally {
      setBusy(false);
    }
  }, []);
  return { busy, error, setError, run };
}

/** A page's view of a host's log: the text shown, one status line, and a clear that is asked first and drops the shown text. */
export function useHostLogView(describe?: (reason: unknown) => string) {
  const action = useHostAction(describe);
  const [note, setNote] = useState<string | null>(null);
  const [log, setLog] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const run = <T,>(work: () => Promise<T>, done: (value: T) => void) => {
    setNote(null);
    action.setError(null);
    void action.run(work, done);
  };
  return {
    busy: action.busy,
    status: action.error ?? note,
    log,
    setLog,
    setNote,
    run,
    confirming,
    askClear: () => setConfirming(true),
    cancelClear: () => setConfirming(false),
    clear: (work: () => Promise<unknown>, cleared: string) => {
      setConfirming(false);
      run(work, () => {
        setLog(null);
        setNote(cleared);
      });
    },
  };
}
