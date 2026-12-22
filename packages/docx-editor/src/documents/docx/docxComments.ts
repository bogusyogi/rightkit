import type { EditorView } from "prosemirror-view";
import type { MarkType } from "prosemirror-model";
import type { Comment } from "@eigenpal/docx-editor-core/types/content";
import type { DocxEditorRef } from "./eigenpalReact.js";

/** Longest comment or reply the panel accepts. */
export const MAX_COMMENT_CHARS = 2000;
/** Upper bound on comment threads listed; a heavily annotated file stays responsive. */
export const MAX_LISTED_THREADS = 300;

export interface CommentAnchor {
  /** Word w14:paraId of the paragraph that holds the selection. */
  paraId: string;
  /** The selected text; the comment is anchored to this phrase. */
  text: string;
}

export interface CommentThread {
  root: Comment;
  replies: Comment[];
}

/** The current selection as a comment anchor, or null when nothing usable is selected. */
export function readCommentAnchor(editor: DocxEditorRef | null): CommentAnchor | null {
  const info = editor?.getSelectionInfo() ?? null;
  if (!info || !info.paraId) return null;
  if (!info.selectedText.trim()) return null;
  return { paraId: info.paraId, text: info.selectedText };
}

/** Group comments into threads. A reply whose parent is missing is shown as its own thread, so
 *  no comment in the file becomes unreachable. */
export function commentThreads(comments: readonly Comment[]): CommentThread[] {
  const known = new Set(comments.map((c) => c.id));
  const roots = comments.filter((c) => c.parentId == null || !known.has(c.parentId));
  return roots.map((root) => ({
    root,
    replies: comments.filter((c) => c.parentId === root.id),
  }));
}

/** A thread's root id followed by every reply id beneath it, however deeply nested. */
export function threadIds(comments: readonly Comment[], rootId: number): number[] {
  const ids = [rootId];
  for (let i = 0; i < ids.length; i++) {
    for (const c of comments) {
      if (c.parentId === ids[i] && !ids.includes(c.id)) ids.push(c.id);
    }
  }
  return ids;
}

/** Remove the comment range marks for the given ids from the document, in one transaction.
 *  Returns false when no mark was found, so the caller can report that nothing changed. */
export function removeCommentMarks(view: EditorView, ids: readonly number[]): boolean {
  const markType = view.state.schema.marks["comment"] as MarkType | undefined;
  if (!markType || ids.length === 0) return false;
  let tr = view.state.tr;
  for (const id of ids) {
    tr = tr.removeMark(0, tr.doc.content.size, markType.create({ commentId: id }));
  }
  if (!tr.docChanged) return false;
  view.dispatch(tr);
  return true;
}
