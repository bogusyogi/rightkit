import { useCallback, useEffect, useRef, useState } from 'react';
import type { Comment } from '@eigenpal/docx-editor-core/types/content';
import type { PagedEditorRef } from '../PagedEditor';
import type { Document } from '@eigenpal/docx-editor-core/types/document';
import { PENDING_COMMENT_ID, revisionParentOf } from '../commentFactories';
import { readCommentPlaces, readCoveredComments, type CommentPlaces } from '../commentPlaces';

interface FloatingCommentBtn {
  top: number;
  left: number;
}

/**
 * Owns the comment-management surface: controlled / uncontrolled routing
 * of the `comments` array, the new-comment workflow state (range,
 * Y-position anchor, `isAddingComment` flag), the floating add-comment
 * button position, the synchronous `commentsRef` mirror, and the
 * orphaned-comments debouncer.
 *
 * Controlled mode: when consumer passes `comments` as a prop, the editor
 * reads it directly and routes every mutation through `onCommentsChange`
 * instead of touching internal state.
 *
 * Uncontrolled mode: internal state owns the array; `onCommentsChange`
 * still fires for parity but is optional.
 */
export function useCommentManagement({
  commentsProp,
  onCommentDelete,
  onCommentsChange,
  pagedEditorRef,
}: {
  commentsProp: Comment[] | undefined;
  onCommentDelete: ((comment: Comment) => void) | undefined;
  onCommentsChange: ((comments: Comment[]) => void) | undefined;
  pagedEditorRef: React.RefObject<PagedEditorRef | null>;
}) {
  const [internalComments, setInternalComments] = useState<Comment[]>([]);
  const isControlledComments = commentsProp !== undefined;
  const comments = isControlledComments ? commentsProp : internalComments;

  const [isAddingComment, setIsAddingComment] = useState(false);
  const [commentSelectionRange, setCommentSelectionRange] = useState<{
    from: number;
    to: number;
  } | null>(null);
  const [addCommentYPosition, setAddCommentYPosition] = useState<number | null>(null);
  const [floatingCommentBtn, setFloatingCommentBtn] = useState<FloatingCommentBtn | null>(null);

  // Synchronous mirrors used by stable callbacks. Assigned on every render so
  // the latest value is always visible from the callbacks that read `.current`.
  const cleanOrphanedCommentsTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const commentsRef = useRef(comments);
  commentsRef.current = comments;
  const isAddingCommentRef = useRef(isAddingComment);
  isAddingCommentRef.current = isAddingComment;
  const onCommentDeleteRef = useRef(onCommentDelete);
  onCommentDeleteRef.current = onCommentDelete;
  const onCommentsChangeRef = useRef(onCommentsChange);
  onCommentsChangeRef.current = onCommentsChange;

  // Unified setter that resolves the new value, mutates internal state when
  // uncontrolled, and always notifies via `onCommentsChange`. Reads through
  // `commentsRef.current` for the functional-update branch so the callback
  // stays stable across renders.
  const setComments = useCallback(
    (next: React.SetStateAction<Comment[]>) => {
      const resolved =
        typeof next === 'function'
          ? (next as (prev: Comment[]) => Comment[])(commentsRef.current)
          : next;
      if (resolved === commentsRef.current) return;
      // Advanced in both modes: a second update before the next render builds on this one.
      // A controlled list is read from props again at that render.
      commentsRef.current = resolved;
      if (!isControlledComments) setInternalComments(resolved);
      onCommentsChangeRef.current?.(resolved);
    },
    [isControlledComments]
  );

  /** Empties the list for a document about to load. A controlled list is the host's: it is not reported empty. */
  const clearOwnComments = useCallback(() => {
    if (!isControlledComments) setComments([]);
  }, [isControlledComments, setComments]);

  // Comments that had a mark in the text at some time, and the threads taken off the list since.
  const markedIdsRef = useRef(new Set<number>());
  const removedRef = useRef(new Map<number, Comment[]>());
  const commentPlacesRef = useRef<CommentPlaces>(new Map());
  const listedRef = useRef<Comment[]>(comments);
  const hadCommentsRef = useRef(false);

  /** Ids of the comments with a mark in the text. Null while there is no view. */
  const readMarkedIds = useCallback(() => {
    const state = pagedEditorRef.current?.getView()?.state;
    const markType = state?.schema.marks.comment;
    if (!state || !markType) return null;
    const ids = new Set<number>();
    state.doc.descendants((node) => {
      for (const mark of node.marks) {
        const id = mark.attrs.commentId as number;
        if (mark.type === markType && id !== PENDING_COMMENT_ID) ids.add(id);
      }
    });
    return ids;
  }, [pagedEditorRef]);

  /** Start with the marks of a file that was just loaded. */
  const noteMarkedComments = useCallback(
    (document: Document) => {
      markedIdsRef.current = readMarkedIds() ?? new Set();
      removedRef.current.clear();
      listedRef.current = [];
      hadCommentsRef.current = false;
      const { content } = document.package.document;
      commentPlacesRef.current = readCommentPlaces(content, markedIdsRef.current);
    },
    [readMarkedIds]
  );

  /** Call before a new comment mark is put on a range: the comments it replaces stay in the file. */
  const keepCoveredComments = useCallback(
    (from: number, to: number) => {
      const doc = pagedEditorRef.current?.getView()?.state.doc;
      if (!doc) return;
      for (const [id, paraId] of readCoveredComments(doc, from, to)) {
        markedIdsRef.current.delete(id);
        if (paraId) commentPlacesRef.current.set(id, paraId);
      }
    },
    [pagedEditorRef]
  );

  // Remember each thread that leaves the list, whoever took it off: undo can bring its mark back.
  useEffect(() => {
    const isListed = new Set(comments.map((c) => c.id));
    for (const { id } of listedRef.current) {
      if (isListed.has(id)) continue;
      const thread = listedRef.current.filter((c) => c.id === id || c.parentId === id);
      removedRef.current.set(id, thread);
    }
    listedRef.current = comments;
    if (comments.length > 0) hadCommentsRef.current = true;
  }, [comments]);

  // Follow the marks: a comment whose text was deleted leaves the list and comes back when undo
  // restores the text. Called debounced from the document-change handler so the user doesn't see
  // comments vanish mid-edit. A comment that never had a mark stays: the engine gives none to the
  // second of two comments on the same words, or to one on a link or a field.
  const cleanOrphanedComments = useCallback(() => {
    if (isAddingCommentRef.current) return;
    const liveIds = readMarkedIds();
    if (!liveIds) return;

    const current = commentsRef.current;
    const listed = new Set(current.map((c) => c.id));
    const gone = new Set<number>();
    for (const c of current) {
      if (c.parentId != null || revisionParentOf(c) != null) continue;
      if (liveIds.has(c.id) || !markedIdsRef.current.has(c.id)) continue;
      // Redo puts a newer comment over it again.
      if (!commentPlacesRef.current.has(c.id)) gone.add(c.id);
    }
    const back: Comment[] = [];
    for (const [id, thread] of removedRef.current) {
      if (!liveIds.has(id)) continue;
      removedRef.current.delete(id);
      if (!listed.has(id)) back.push(...thread);
    }
    for (const id of liveIds) markedIdsRef.current.add(id);
    if (gone.size === 0 && back.length === 0) return;

    const isGone = (c: Comment) => gone.has(c.id) || (c.parentId != null && gone.has(c.parentId));
    for (const c of current) if (gone.has(c.id)) onCommentDeleteRef.current?.(c);
    setComments((prev) => [...prev.filter((c) => !isGone(c)), ...back]);
  }, [readMarkedIds, setComments]);

  // Unmount cleanup for the orphan-cleanup debouncer.
  useEffect(() => {
    return () => {
      if (cleanOrphanedCommentsTimerRef.current) {
        clearTimeout(cleanOrphanedCommentsTimerRef.current);
      }
    };
  }, []);

  return {
    comments,
    setComments,
    clearOwnComments,
    isAddingComment,
    setIsAddingComment,
    isAddingCommentRef,
    commentSelectionRange,
    setCommentSelectionRange,
    addCommentYPosition,
    setAddCommentYPosition,
    floatingCommentBtn,
    setFloatingCommentBtn,
    cleanOrphanedCommentsTimerRef,
    cleanOrphanedComments,
    noteMarkedComments,
    keepCoveredComments,
    commentPlacesRef,
    hadCommentsRef,
    commentsRef,
  };
}
