import { useCallback, useRef, useState, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
import { splitDeeplinkUrls } from "@rightkit/agent-ui-core/lib/sessionLinks";

/** Deeplinks waiting to be opened: the queue, its in-progress flag and the signal that wakes the reader. */
export function useDeeplinkQueue() {
  const [, setRecipeDeeplinkSignal] = useState(0);
  const recipeDeeplinkQueue = useRef<string[]>([]);
  const recipeDeeplinkProcessing = useRef(false);
  return { setRecipeDeeplinkSignal, recipeDeeplinkQueue, recipeDeeplinkProcessing };
}

export function queueDeeplinks(
  queue: MutableRefObject<string[]>,
  setSignal: Dispatch<SetStateAction<number>>,
  urls: string[],
) {
  if (!urls.length) return;
  queue.current.push(...urls);
  setSignal((value) => value + 1);
}

/** Opens the last session the links name, then queues the recipe links among them. */
export function openIncomingDeeplinks(
  urls: string[],
  target: {
    recipePrefix: string;
    sessionProtocol: string;
    openSession: (sessionId: string) => void;
    queue: MutableRefObject<string[]>;
    setSignal: Dispatch<SetStateAction<number>>;
  },
) {
  const { recipeUrls, sessionId } = splitDeeplinkUrls(urls, target.recipePrefix, target.sessionProtocol);
  if (sessionId) {
    target.openSession(sessionId);
  }
  queueDeeplinks(target.queue, target.setSignal, recipeUrls);
}

/** The host's incoming links: a session link opens that session on the session pane, recipe links are queued. */
export function useIncomingDeeplinks({
  recipePrefix,
  sessionProtocol,
  setSelectedId,
  setPane,
}: {
  recipePrefix: string;
  sessionProtocol: string;
  setSelectedId: (sessionId: string) => void;
  setPane: (pane: "session") => void;
}) {
  const { setRecipeDeeplinkSignal, recipeDeeplinkQueue, recipeDeeplinkProcessing } = useDeeplinkQueue();
  const enqueueRecipeDeeplinks = useCallback(
    (urls: string[]) => {
      openIncomingDeeplinks(urls, {
        recipePrefix,
        sessionProtocol,
        openSession: (sessionId) => {
          setSelectedId(sessionId);
          setPane("session");
        },
        queue: recipeDeeplinkQueue,
        setSignal: setRecipeDeeplinkSignal,
      });
    },
    [recipeDeeplinkQueue, recipePrefix, sessionProtocol, setPane, setRecipeDeeplinkSignal, setSelectedId],
  );
  return { enqueueRecipeDeeplinks, setRecipeDeeplinkSignal, recipeDeeplinkQueue, recipeDeeplinkProcessing };
}

/**
 * Opens the queued links one at a time, in the order they arrived. A link leaves the queue before it is opened, so it
 * is opened once; stopping keeps the rest queued.
 */
export async function drainDeeplinkQueue(
  queue: MutableRefObject<string[]>,
  open: (url: string) => Promise<void>,
  cancelled: () => boolean,
) {
  while (!cancelled()) {
    const url = queue.current.shift();
    if (!url) break;
    await open(url);
  }
}
