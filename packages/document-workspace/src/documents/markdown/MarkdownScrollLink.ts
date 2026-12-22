import { useEffect, type RefObject } from "react";
import type { EditorView as CodeMirrorView } from "@codemirror/view";
import type { EditorView as ProseMirrorView } from "prosemirror-view";

/** A top-level rendered block and the logical source range the projection recorded for it. */
interface SourceSpan {
  readonly pos: number;
  readonly from: number;
  readonly to: number;
}

/** A programmatic scroll is ignored for this long after it is written, while the element settles. */
const ECHO_WINDOW_MS = 120;

function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

function sourceSpans(view: ProseMirrorView): SourceSpan[] {
  const spans: SourceSpan[] = [];
  view.state.doc.forEach((node, offset) => {
    const from = Number(node.attrs.sourceFrom ?? -1);
    const to = Number(node.attrs.sourceTo ?? -1);
    if (Number.isInteger(from) && Number.isInteger(to) && from >= 0 && to >= from) {
      spans.push({ pos: offset, from, to });
    }
  });
  return spans;
}

/**
 * Source offset at the top edge of the rendered page. The top visible block is found by hit-testing
 * the scroll area's top edge; inside a tall block the offset is interpolated across its source range.
 */
export function sourceOffsetAtPageTop(view: ProseMirrorView, scroller: HTMLElement): number | null {
  const box = scroller.getBoundingClientRect();
  const probeY = box.top + 2;
  const hit = view.posAtCoords({ left: box.left + box.width / 2, top: probeY });
  if (!hit) return null;
  const $pos = view.state.doc.resolve(hit.pos);
  const pos = $pos.depth >= 1 ? $pos.before(1) : hit.pos;
  const span = sourceSpans(view).find((candidate) => candidate.pos === pos);
  const dom = view.nodeDOM(pos);
  if (!span || !(dom instanceof HTMLElement)) return null;
  const rect = dom.getBoundingClientRect();
  const fraction = clamp01((probeY - rect.top) / Math.max(1, rect.height));
  return span.from + fraction * (span.to - span.from);
}

/**
 * The scrollTop that puts the rendered point for a source offset at the top of the page scroll area.
 * Null when no block carries a source range that covers the offset.
 */
export function pageScrollTopForSourceOffset(
  view: ProseMirrorView,
  scroller: HTMLElement,
  offset: number,
): number | null {
  const spans = sourceSpans(view);
  if (spans.length === 0) return null;
  let span = spans[0];
  for (const candidate of spans) {
    if (candidate.from <= offset) span = candidate;
    else break;
  }
  if (!span) return null;
  const dom = view.nodeDOM(span.pos);
  if (!(dom instanceof HTMLElement)) return null;
  const rect = dom.getBoundingClientRect();
  const box = scroller.getBoundingClientRect();
  const fraction = clamp01((offset - span.from) / Math.max(1, span.to - span.from));
  return scroller.scrollTop + (rect.top + fraction * rect.height - box.top);
}

/** Source offset at the top edge of the source editor's viewport. */
function sourceOffsetAtEditorTop(view: CodeMirrorView): number {
  const box = view.scrollDOM.getBoundingClientRect();
  const hit = view.posAtCoords({ x: box.left + 16, y: box.top + 2 });
  return hit ?? view.lineBlockAtHeight(view.scrollDOM.scrollTop).from;
}

/**
 * Two-way scroll link between the source editor and the rendered page, keyed on source offsets.
 * Scroll events that our own programmatic writes cause are ignored for a short window, which breaks
 * the feedback loop. Only the element the user is scrolling drives the other one.
 */
export function useMarkdownScrollLink({
  enabled,
  pageViewRef,
  sourceViewRef,
}: {
  enabled: boolean;
  pageViewRef: RefObject<ProseMirrorView | null>;
  sourceViewRef: RefObject<CodeMirrorView | null>;
}): void {
  useEffect(() => {
    if (!enabled) return;
    const echoes = new Map<HTMLElement, number>();
    const isEcho = (element: HTMLElement): boolean => {
      const until = echoes.get(element);
      if (until === undefined) return false;
      const now = performance.now();
      if (now < until) {
        echoes.set(element, now + ECHO_WINDOW_MS);
        return true;
      }
      echoes.delete(element);
      return false;
    };
    const writeScrollTop = (element: HTMLElement, top: number) => {
      if (Math.abs(element.scrollTop - top) <= 1) return;
      element.scrollTop = top;
      echoes.set(element, performance.now() + ECHO_WINDOW_MS);
    };
    const onScroll = (event: Event) => {
      const target = event.target;
      if (!(target instanceof HTMLElement)) return;
      const page = pageViewRef.current;
      const source = sourceViewRef.current;
      if (!page || page.isDestroyed || !source) return;
      const pageScroller = page.dom.closest<HTMLElement>("[data-document-scroll]");
      const sourceScroller = source.scrollDOM;
      if (!pageScroller) return;
      if (target === pageScroller) {
        if (isEcho(target)) return;
        const offset = sourceOffsetAtPageTop(page, pageScroller);
        if (offset === null) return;
        const clamped = Math.min(Math.round(offset), source.state.doc.length);
        writeScrollTop(sourceScroller, source.lineBlockAt(clamped).top);
      } else if (target === sourceScroller) {
        if (isEcho(target)) return;
        const top = pageScrollTopForSourceOffset(
          page,
          pageScroller,
          sourceOffsetAtEditorTop(source),
        );
        if (top === null) return;
        writeScrollTop(pageScroller, top);
      }
    };
    document.addEventListener("scroll", onScroll, { capture: true, passive: true });
    return () => document.removeEventListener("scroll", onScroll, { capture: true });
  }, [enabled, pageViewRef, sourceViewRef]);
}
