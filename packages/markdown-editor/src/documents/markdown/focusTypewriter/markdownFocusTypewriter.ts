import { scrollBehaviorForMotion } from "@rightkit/document-core/state/motion";
import { NodeSelection, Plugin, PluginKey, type EditorState, type Transaction } from "prosemirror-state";
import { Decoration, DecorationSet, type EditorView } from "prosemirror-view";
import "./markdownFocusTypewriter.css";

/** Rendered-page writing aids. Both are view-only: they never change the document text. */
export interface MarkdownFocusTypewriterMode {
  /** Dim every text block except the one that holds the caret. */
  readonly focus: boolean;
  /** Keep the caret line at the vertical centre of the scroll area while the caret moves. */
  readonly typewriter: boolean;
}

const MODE_OFF: MarkdownFocusTypewriterMode = { focus: false, typewriter: false };

export const markdownFocusTypewriterKey = new PluginKey<MarkdownFocusTypewriterMode>(
  "markdownFocusTypewriter",
);

/** Attach a mode change to a transaction. The plugin reads it on apply; no document change occurs. */
export function setMarkdownFocusTypewriterMode(
  transaction: Transaction,
  mode: MarkdownFocusTypewriterMode,
): Transaction {
  return transaction.setMeta(markdownFocusTypewriterKey, mode);
}

export function readMarkdownFocusTypewriterMode(state: EditorState): MarkdownFocusTypewriterMode {
  return markdownFocusTypewriterKey.getState(state) ?? MODE_OFF;
}

/** The range to keep undimmed: the innermost text block holding the caret, else its top-level block. */
function currentBlockRange(state: EditorState): { from: number; to: number } | null {
  const selection = state.selection;
  if (selection instanceof NodeSelection) return { from: selection.from, to: selection.to };
  const $head = selection.$head;
  for (let depth = $head.depth; depth >= 1; depth--) {
    if ($head.node(depth).isTextblock) {
      return { from: $head.before(depth), to: $head.after(depth) };
    }
  }
  if ($head.depth >= 1) return { from: $head.before(1), to: $head.after(1) };
  return null;
}

/** Move the caret line to the vertical centre of the nearest Markdown scroll area. */
function centreCaretLine(view: EditorView): void {
  const scroller = view.dom.closest<HTMLElement>("[data-document-scroll]");
  if (!scroller) return;
  requestAnimationFrame(() => {
    if (!view.dom.isConnected) return;
    let coords: { top: number; bottom: number };
    try {
      coords = view.coordsAtPos(view.state.selection.head);
    } catch {
      // The caret position has no layout box yet (for example inside a hidden surface).
      return;
    }
    const box = scroller.getBoundingClientRect();
    const delta = (coords.top + coords.bottom) / 2 - (box.top + box.height / 2);
    if (Math.abs(delta) < 2) return;
    scroller.scrollBy({ top: delta, behavior: scrollBehaviorForMotion() });
  });
}

/**
 * Focus and typewriter modes for the rendered Markdown page. Focus adds one node decoration to the
 * caret block and a data attribute on the editor root; CSS dims the other text blocks. Typewriter
 * re-centres the caret after each caret move made while the editor has focus, and once when turned on.
 */
export function markdownFocusTypewriterPlugin(): Plugin<MarkdownFocusTypewriterMode> {
  return new Plugin<MarkdownFocusTypewriterMode>({
    key: markdownFocusTypewriterKey,
    state: {
      init: () => MODE_OFF,
      apply(transaction, value) {
        const requested = transaction.getMeta(markdownFocusTypewriterKey) as
          | MarkdownFocusTypewriterMode
          | undefined;
        if (!requested) return value;
        if (requested.focus === value.focus && requested.typewriter === value.typewriter) return value;
        return { focus: requested.focus, typewriter: requested.typewriter };
      },
    },
    props: {
      attributes(state): Record<string, string> {
        return readMarkdownFocusTypewriterMode(state).focus
          ? { "data-vr-focus-mode": "on" }
          : {};
      },
      decorations(state) {
        if (!readMarkdownFocusTypewriterMode(state).focus) return DecorationSet.empty;
        const range = currentBlockRange(state);
        if (!range) return DecorationSet.empty;
        return DecorationSet.create(state.doc, [
          Decoration.node(range.from, range.to, { "data-vr-focus-current": "" }),
        ]);
      },
    },
    view() {
      return {
        update(view, previousState) {
          const mode = readMarkdownFocusTypewriterMode(view.state);
          if (!mode.typewriter) return;
          const wasTypewriter = readMarkdownFocusTypewriterMode(previousState).typewriter;
          if (!wasTypewriter) {
            centreCaretLine(view);
            return;
          }
          if (view.state.selection !== previousState.selection && view.hasFocus()) {
            centreCaretLine(view);
          }
        },
      };
    },
  });
}
