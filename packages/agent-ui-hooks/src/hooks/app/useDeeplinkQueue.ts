import { useRef, useState, type Dispatch, type MutableRefObject, type SetStateAction } from "react";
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
  if (sessionId) target.openSession(sessionId);
  queueDeeplinks(target.queue, target.setSignal, recipeUrls);
}
