import { useCallback, useEffect, useRef, useState } from "react";
import type { IframeFind, SearchOptions, SearchProvider, SearchResult } from "../lib/searchUtils.js";

export function useReaderFindProvider(findOpen: boolean) {
  const findRegistry = useRef<Map<string, IframeFind>>(new Map());
  const [{ findProvider, changed }] = useState<{ findProvider: SearchProvider; changed: () => void }>(() => {
    let counts: { api: IframeFind; count: number }[] = [];
    let total = 0;
    let active = -1;
    let current: { q: string; opts: SearchOptions } | null = null;
    let pending: ReturnType<typeof setTimeout> | undefined;
    const listeners = new Set<(result: SearchResult) => void>();
    const ordered = () =>
      [...findRegistry.current.values()].sort(
        (a, b) => (a.el()?.getBoundingClientRect().top ?? 0) - (b.el()?.getBoundingClientRect().top ?? 0)
      );
    const repaint = (scroll = true) => {
      let acc = 0;
      for (const c of counts) {
        const localActive = active >= acc && active < acc + c.count ? active - acc : -1;
        c.api.paint(localActive, scroll);
        acc += c.count;
      }
    };
    const recount = (q: string, opts: SearchOptions) => {
      counts = ordered().map((api) => ({ api, count: api.search(q, opts) }));
      total = counts.reduce((s, c) => s + c.count, 0);
    };
    /** Search again after a frame came, went or loaded, staying on the same match without scrolling. */
    const refresh = () => {
      if (!current) return;
      let acc = 0;
      let at: { api: IframeFind; local: number } | null = null;
      for (const c of counts) {
        if (active >= acc && active < acc + c.count) at = { api: c.api, local: active - acc };
        acc += c.count;
      }
      recount(current.q, current.opts);
      active = total > 0 ? 0 : -1;
      let before = 0;
      for (const c of counts) {
        if (at && c.api === at.api && c.count > 0) active = before + Math.min(at.local, c.count - 1);
        before += c.count;
      }
      repaint(false);
      const result = { count: total, activeIndex: active };
      listeners.forEach((listener) => listener(result));
    };
    const provider: SearchProvider = {
      supportsMatchCase: true,
      supportsWholeWord: true,
      find: (q, opts) => {
        current = q ? { q, opts } : null;
        recount(q, opts);
        active = total > 0 ? 0 : -1;
        repaint();
        return { count: total, activeIndex: active };
      },
      next: () => {
        if (total) {
          active = (active + 1) % total;
          repaint();
        }
        return { count: total, activeIndex: active };
      },
      prev: () => {
        if (total) {
          active = (active - 1 + total) % total;
          repaint();
        }
        return { count: total, activeIndex: active };
      },
      close: () => {
        clearTimeout(pending);
        current = null;
        ordered().forEach((api) => api.clear());
        counts = [];
        total = 0;
        active = -1;
      },
      subscribe: (listener) => {
        listeners.add(listener);
        return () => {
          listeners.delete(listener);
        };
      },
    };
    return {
      findProvider: provider,
      changed: () => {
        if (!current) return;
        clearTimeout(pending);
        pending = setTimeout(refresh, 100);
      },
    };
  });
  const registerFind = useCallback(
    (id: string, api: IframeFind | null) => {
      if (api) findRegistry.current.set(id, api);
      else findRegistry.current.delete(id);
      changed();
    },
    [changed],
  );

  useEffect(() => {
    if (!findOpen) findProvider.close();
  }, [findOpen, findProvider]);

  return { findProvider, registerFind };
}
