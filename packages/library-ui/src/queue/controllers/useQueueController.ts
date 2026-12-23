import { useCallback, useEffect, useRef, type SetStateAction } from "react";
import { useEngineEvents } from "../hooks/useEngineEvents.js";
import { formatInvokeError } from "../lib/errorMessage.js";
import type { QueueClient } from "./queueClient.js";
import { useQueueActions, type QueueActionLabels } from "./useQueueActions.js";
import { useQueueIntake } from "./useQueueIntake.js";
import { useQueueStore } from "./useQueueStore.js";

/** The queue of a host: rows, intake, actions, engine events and lifecycle state. */
export function useQueueController(args: {
  client: QueueClient;
  /** The queue is on screen; each return to it re-reads the persisted queue. */
  visible: boolean;
  /** Stable callbacks: they are effect dependencies. */
  reportError: (message: string) => void;
  notify: (message: string | null) => void;
  onDetailRerun?: () => void;
  labels: QueueActionLabels;
  /** Passed to `useEngineEvents`. */
  fallbackWithoutSnapshot?: boolean;
}) {
  const { client, visible, reportError, notify, onDetailRerun, labels } = args;
  const store = useQueueStore(labels);
  const { insertJobs, beginSnapshot, applySnapshot } = store;
  const clientRef = useRef(client);
  clientRef.current = client;

  // The first snapshot comes from the engine subscription (useEngineEvents), so
  // the first visible run of this effect skips its own get_jobs.
  const firstLoadRef = useRef(true);
  useEffect(() => {
    if (!visible) return;
    if (firstLoadRef.current) {
      firstLoadRef.current = false;
      return;
    }
    const seq = beginSnapshot();
    clientRef.current
      .getJobs()
      .then((persisted) => applySnapshot(seq, persisted))
      .catch((e) => reportError(formatInvokeError(e)));
  }, [visible, beginSnapshot, applySnapshot, reportError]);

  const intake = useQueueIntake({ client, insertJobs, notify, reportError, labels });
  const actions = useQueueActions({ client, store, notify, reportError, labels, onDetailRerun });

  // One identity: it is an effect dependency of useEngineEvents.
  const setErr = useCallback(
    (message: SetStateAction<string | null>) => {
      if (typeof message === "string" && message) reportError(message);
    },
    [reportError],
  );

  // One hook owns the engine subscription: snapshot, job events, lifecycle and
  // auto-continue after sign-in (#178).
  const engineLifecycle = useEngineEvents({
    jobsRef: store.jobsRef,
    setJobs: store.setJobs,
    setErr,
    retryAfterSignin: actions.retryAfterSignin,
    earlyEvents: store.earlyEventsRef,
    touched: store.touchedRef,
    beginSnapshot,
    applySnapshot,
    jobReady: labels.jobReady,
    fallbackWithoutSnapshot: args.fallbackWithoutSnapshot,
  });

  // While the engine is mid-restart or terminal-down the submit affordance must
  // visibly disable. Booting and ready show nothing.
  const state = engineLifecycle?.state;
  const bannerTone: "recovering" | "down" | null =
    state === "recovering" || state === "down" ? state : null;

  return {
    jobs: store.jobs,
    announcement: store.announcement,
    ...intake,
    ...actions,
    engineLifecycle,
    bannerTone,
    submitBlocked: bannerTone !== null,
  };
}
