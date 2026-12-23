import { useRef, useState, type Dispatch, type MutableRefObject, type SetStateAction } from "react";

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
