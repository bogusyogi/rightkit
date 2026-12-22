// Find for a plain-text message body, which the host draws in its own document (HTML bodies are
// searched inside their EmailFrame). The host styles ::highlight(search-match) on that element.
import { useCallback, useRef } from "react";
import {
  applyHighlights,
  findLiteralMatches,
  getVisibleTextNodes,
  mapOffsetToDOM,
  type IframeFind,
  type SearchOptions,
  type TextMatch,
} from "../lib/searchUtils.js";

// One highlight registry serves the whole document, so every body's ranges are painted together.
const painted = new Map<IframeFind, { ranges: Range[]; active: number }>();

function repaint() {
  const ranges: Range[] = [];
  let active = -1;
  for (const p of painted.values()) {
    if (p.active >= 0) active = ranges.length + p.active;
    ranges.push(...p.ranges);
  }
  applyHighlights(ranges, active);
}

function scrollToRange(el: HTMLElement, range: Range) {
  for (let box = el.parentElement; box; box = box.parentElement) {
    if (box.scrollHeight > box.clientHeight && /auto|scroll/.test(getComputedStyle(box).overflowY)) {
      const view = box.getBoundingClientRect();
      box.scrollBy({ top: range.getBoundingClientRect().top - view.top - view.height / 2 });
      return;
    }
  }
}

function textFind(el: HTMLElement): IframeFind {
  let matches: TextMatch[] = [];
  const clear = () => {
    matches = [];
    if (painted.delete(api)) repaint();
  };
  const api: IframeFind = {
    el: () => el,
    search: (q: string, opts: SearchOptions) => {
      clear();
      if (!q) return 0;
      const text = getVisibleTextNodes(el).map((n) => n.node.nodeValue || "").join("");
      matches = findLiteralMatches(text, q, opts);
      return matches.length;
    },
    paint: (activeLocalIndex: number, scroll = true) => {
      const nodes = getVisibleTextNodes(el);
      const ranges = matches.map((m) => {
        const start = mapOffsetToDOM(nodes, m.start);
        const end = mapOffsetToDOM(nodes, m.end);
        const range = document.createRange();
        range.setStart(start.node, start.offset);
        range.setEnd(end.node, end.offset);
        return range;
      });
      painted.set(api, { ranges, active: activeLocalIndex });
      repaint();
      const active = ranges[activeLocalIndex];
      if (active && scroll) scrollToRange(el, active);
    },
    clear,
  };
  return api;
}

/** A ref for the element holding a message's plain text; `text` makes a changed body register anew. */
export function useTextFind(
  id: string,
  text: string | null,
  registerFind?: (id: string, api: IframeFind | null) => void,
) {
  const attached = useRef<IframeFind | null>(null);
  return useCallback(
    (el: HTMLElement | null) => {
      attached.current?.clear();
      attached.current = el && text !== null ? textFind(el) : null;
      registerFind?.(id, attached.current);
    },
    [id, text, registerFind],
  );
}
