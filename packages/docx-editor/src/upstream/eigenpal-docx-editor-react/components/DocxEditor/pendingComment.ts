import type { EditorState, Transaction } from 'prosemirror-state';

/**
 * Ends a comment that is being written: its mark goes, and `commentId` takes its place when the comment was
 * submitted. The mark itself says where the text is now; the positions noted when the comment was started are
 * wrong after any edit before them.
 */
export function endPendingComment(state: EditorState, pendingId: number, commentId?: number): Transaction {
  const { comment } = state.schema.marks;
  const pending = comment.create({ commentId: pendingId });
  const tr = state.tr;
  state.doc.descendants((node, pos) => {
    if (!node.isInline || !pending.isInSet(node.marks)) return;
    tr.removeMark(pos, pos + node.nodeSize, pending);
    if (commentId !== undefined) tr.addMark(pos, pos + node.nodeSize, comment.create({ commentId }));
  });
  return tr;
}
