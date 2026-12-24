// Scrolls a page to the part a link asked for, once the page has its content. Imports only `react`.
import { useEffect, type RefObject } from "react";

/** When `ready` and `anchor` names one of `targets`, brings it to the top and then calls `done`. */
export function useScrollToAnchor(ready: boolean, anchor: string | null | undefined, targets: Record<string, RefObject<HTMLElement | null>>, done: () => void): void {
  useEffect(() => {
    if (!ready || !anchor || !Object.prototype.hasOwnProperty.call(targets, anchor)) return;
    targets[anchor]?.current?.scrollIntoView({ block: "start" });
    done();
  }, [ready, anchor]);
}
