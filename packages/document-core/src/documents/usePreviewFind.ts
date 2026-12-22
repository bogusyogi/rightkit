import { useCallback, useEffect, useRef, type RefObject } from "react";
import type { SearchOptions, SearchProvider, SearchResult } from "./types.js";

/** The in-frame find protocol (one set of postMessage senders per preview kind). */
export interface PreviewFindProtocol {
  clear: (iframe: HTMLIFrameElement | null, sessionId: string) => void;
  query: (
    iframe: HTMLIFrameElement | null,
    sessionId: string,
    requestId: number,
    query: string,
    options: SearchOptions,
  ) => void;
  step: (
    iframe: HTMLIFrameElement | null,
    sessionId: string,
    requestId: number,
    delta: number,
  ) => void;
}

interface PreviewFindDeps {
  iframeRef: RefObject<HTMLIFrameElement | null>;
  sessionId: string;
  /** Register the provider only while the frame has findable content (the caller's activation condition). */
  enabled: boolean;
  kind: SearchProvider["kind"];
  protocol: PreviewFindProtocol;
  registerSearchProvider: (provider: SearchProvider | null) => void;
}

/**
 * A SearchProvider that drives an in-frame find engine (interactive HTML or MDX preview) over
 * postMessage. The sandboxed (opaque-origin) frame can't be read by the app, so each find/step posts a
 * requestId and the matching FIND_RESULT — routed in by the caller via the returned `resolveFindResult`
 * — settles the FindBar's promise. A reply later than 1500 ms counts as no matches, but a late reply to
 * the newest request is pushed through `subscribe` so the count corrects. `useHtmlPreviewFind` and
 * `useMdxPreviewFind` are thin wrappers that supply the per-kind protocol + activation condition.
 */
export function usePreviewFind({
  iframeRef,
  sessionId,
  enabled,
  kind,
  protocol,
  registerSearchProvider,
}: PreviewFindDeps) {
  const findReqRef = useRef(0);
  const findPendingRef = useRef<Map<number, (r: SearchResult) => void>>(new Map());

  const resolveFindResult = useCallback((requestId: number, result: SearchResult) => {
    const resolve = findPendingRef.current.get(requestId);
    if (resolve) {
      findPendingRef.current.delete(requestId);
      resolve(result);
    }
  }, []);

  useEffect(() => {
    if (!enabled) return;
    const listeners = new Set<(query: string, result: SearchResult) => void>();
    // The newest request that timed out. Its reply may still arrive and is pushed to listeners.
    let lateId: number | null = null;
    let lastQuery = "";
    const post = (query: string, send: (id: number) => void): Promise<SearchResult> =>
      new Promise((resolve) => {
        const id = ++findReqRef.current;
        // A newer request makes an earlier late reply stale.
        if (lateId !== null) findPendingRef.current.delete(lateId);
        lateId = null;
        let timedOut = false;
        const timeout = window.setTimeout(() => {
          timedOut = true;
          if (id === findReqRef.current) lateId = id;
          else findPendingRef.current.delete(id);
          resolve({ count: 0, activeIndex: -1 });
        }, 1500);
        findPendingRef.current.set(id, (r) => {
          window.clearTimeout(timeout);
          resolve(r);
          if (timedOut) {
            for (const listener of listeners) listener(query, r);
          }
        });
        send(id);
      });
    const provider: SearchProvider = {
      kind,
      canReplace: false,
      supportsMatchCase: true,
      supportsWholeWord: true,
      supportsRegex: true,
      find: (q, options) => {
        lastQuery = q;
        if (!q) {
          protocol.clear(iframeRef.current, sessionId);
          return { count: 0, activeIndex: -1 };
        }
        return post(q, (id) => protocol.query(iframeRef.current, sessionId, id, q, options));
      },
      next: () => post(lastQuery, (id) => protocol.step(iframeRef.current, sessionId, id, 1)),
      prev: () => post(lastQuery, (id) => protocol.step(iframeRef.current, sessionId, id, -1)),
      close: () => protocol.clear(iframeRef.current, sessionId),
      subscribe: (listener) => {
        listeners.add(listener);
        return () => {
          listeners.delete(listener);
        };
      },
    };
    registerSearchProvider(provider);
    return () => {
      protocol.clear(iframeRef.current, sessionId);
      registerSearchProvider(null);
    };
    // protocol + iframeRef are stable (module-level senders / a ref); re-arm only on the activation inputs.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [
    enabled,
    sessionId,
    kind,
    registerSearchProvider,
    protocol.step,
    protocol.query,
    protocol.clear,
    iframeRef.current,
  ]);

  return { resolveFindResult };
}
