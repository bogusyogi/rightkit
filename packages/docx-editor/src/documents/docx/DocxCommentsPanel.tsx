import { useMemo, useState, type RefObject } from "react";
import type { EditorView } from "prosemirror-view";
import type { Comment } from "@eigenpal/docx-editor-core/types/content";
import { formatDate, getCommentText, truncateText } from "@eigenpal/docx-editor-core/utils/comments";
import type { DocxEditorRef } from "./eigenpalReact.js";
import {
  commentThreads,
  MAX_COMMENT_CHARS,
  MAX_LISTED_THREADS,
  readCommentAnchor,
  removeCommentMarks,
  threadIds,
  type CommentAnchor,
} from "./docxComments.js";
import { effectiveReviewName, MAX_REVIEW_NAME_CHARS } from "./docxReviewName.js";
import {
  railBodyClass,
  railButtonClass,
  railCardClass,
  railEmptyClass,
  railErrorClass,
  railFieldClass,
  railMetaClass,
  railNoteClass,
  railPrimaryButtonClass,
  railQuoteClass,
} from "./docxReviewClasses.js";

interface Props {
  view: EditorView | null;
  editorRef: RefObject<DocxEditorRef | null>;
  /** False in Read mode: threads show, but adding, replying, resolving and deleting do not. */
  editable: boolean;
  comments: Comment[];
  onCommentsChange: (next: Comment[]) => void;
  /** Called after a comment action changes the document. */
  onEdited: () => void;
  /** The typed reviewer name, and its setter. */
  reviewName: string;
  onReviewNameChange: (raw: string) => void;
}

/** Comments: the reviewer name, then threads; add, reply, resolve and delete while editing. */
export function DocxCommentsPanel({
  view,
  editorRef,
  editable,
  comments,
  onCommentsChange,
  onEdited,
  reviewName,
  onReviewNameChange,
}: Props) {
  const author = effectiveReviewName(reviewName);
  const [error, setError] = useState<string | null>(null);
  const [anchor, setAnchor] = useState<CommentAnchor | null>(null);
  const [draft, setDraft] = useState("");
  const [replyingTo, setReplyingTo] = useState<number | null>(null);
  const [replyDraft, setReplyDraft] = useState("");

  const threads = useMemo(() => commentThreads(comments), [comments]);
  const shownThreads = threads.slice(0, MAX_LISTED_THREADS);

  const fail = (message: string) => setError(message);

  const startComment = () => {
    const found = readCommentAnchor(editorRef.current);
    if (!found) {
      fail("Select some text in the document first, then add the comment.");
      return;
    }
    setError(null);
    setAnchor(found);
    setDraft("");
  };

  const cancelComment = () => {
    setAnchor(null);
    setDraft("");
    setError(null);
  };

  const postComment = () => {
    const text = draft.trim();
    const editor = editorRef.current;
    if (!anchor || !editor) return fail("Select some text in the document first, then add the comment.");
    if (!text) return fail("Type a comment first.");
    if (text.length > MAX_COMMENT_CHARS) {
      return fail(`Comments can be ${MAX_COMMENT_CHARS} characters at most.`);
    }
    const id = editor.addComment({
      paraId: anchor.paraId,
      text,
      author,
      search: anchor.text,
    });
    if (id === null) {
      return fail(
        "Couldn't attach the comment. The selected text must appear only once in its paragraph.",
      );
    }
    cancelComment();
    onEdited();
  };

  const postReply = (parentId: number) => {
    const text = replyDraft.trim();
    const editor = editorRef.current;
    if (!editor) return fail("The document is still loading.");
    if (!text) return fail("Type a reply first.");
    if (text.length > MAX_COMMENT_CHARS) {
      return fail(`Replies can be ${MAX_COMMENT_CHARS} characters at most.`);
    }
    const id = editor.replyToComment(parentId, text, author);
    if (id === null) return fail("That comment is no longer in the document.");
    setReplyingTo(null);
    setReplyDraft("");
    setError(null);
    onEdited();
  };

  const resolve = (id: number) => {
    const editor = editorRef.current;
    if (!editor) return fail("The document is still loading.");
    editor.resolveComment(id);
    setError(null);
    onEdited();
  };

  const remove = (rootId: number) => {
    if (!view) return fail("The document is still loading.");
    const ids = threadIds(comments, rootId);
    if (!removeCommentMarks(view, ids)) {
      return fail("Couldn't delete the comment. Its text is no longer in the document.");
    }
    const gone = new Set(ids);
    onCommentsChange(comments.filter((c) => !gone.has(c.id)));
    setError(null);
    onEdited();
  };

  return (
    <div className={railBodyClass}>
      <div className="space-y-1">
        <label className="block text-xs text-muted" htmlFor="docx-review-name">
          Your name on comments and changes
        </label>
        <input
          id="docx-review-name"
          type="text"
          className={railFieldClass}
          maxLength={MAX_REVIEW_NAME_CHARS}
          value={reviewName}
          placeholder="Reviewer"
          onChange={(e) => onReviewNameChange(e.target.value)}
        />
      </div>
      {editable && !anchor && (
        <div className="space-y-2">
          <button type="button" className={railButtonClass} onClick={startComment}>
            Comment on selection
          </button>
        </div>
      )}
      {editable && anchor && (
        <form
          className={railCardClass}
          onSubmit={(e) => {
            e.preventDefault();
            postComment();
          }}
        >
          <div className={railMetaClass}>New comment</div>
          <p className={railQuoteClass}>{truncateText(anchor.text, 200)}</p>
          <label className="block text-xs text-muted" htmlFor="docx-new-comment">
            Comment text
          </label>
          <textarea
            id="docx-new-comment"
            className={railFieldClass}
            rows={3}
            value={draft}
            onChange={(e) => setDraft(e.target.value)}
          />
          <div className="flex gap-2">
            <button type="submit" className={railPrimaryButtonClass}>
              Add comment
            </button>
            <button type="button" className={railButtonClass} onClick={cancelComment}>
              Cancel
            </button>
          </div>
        </form>
      )}
      {error && <p role="alert" className={railErrorClass}>{error}</p>}
      {threads.length === 0 && <p className={railEmptyClass}>This document has no comments.</p>}
      {threads.length > shownThreads.length && (
        <p className={railNoteClass}>
          Showing the first {shownThreads.length} of {threads.length} threads.
        </p>
      )}
      <ol className="space-y-3" aria-label="Comments">
        {shownThreads.map(({ root, replies }) => (
          <li key={root.id} className={railCardClass} aria-label={`Comment by ${root.author || "unknown author"}`}>
            <CommentBody comment={root} />
            {replies.map((reply) => (
              <div key={reply.id} className="ml-3 border-l border-line pl-3">
                <CommentBody comment={reply} />
              </div>
            ))}
            {editable && (
              <div className="flex flex-wrap gap-2">
                <button
                  type="button"
                  className={railButtonClass}
                  aria-expanded={replyingTo === root.id}
                  onClick={() => {
                    setError(null);
                    setReplyDraft("");
                    setReplyingTo(replyingTo === root.id ? null : root.id);
                  }}
                >
                  Reply
                </button>
                {!root.done && (
                  <button
                    type="button"
                    className={railButtonClass}
                    aria-label={`Resolve comment by ${root.author || "unknown author"}`}
                    onClick={() => resolve(root.id)}
                  >
                    Resolve
                  </button>
                )}
                <button
                  type="button"
                  className={railButtonClass}
                  aria-label={`Delete comment by ${root.author || "unknown author"} and its replies`}
                  onClick={() => remove(root.id)}
                >
                  Delete
                </button>
              </div>
            )}
            {editable && replyingTo === root.id && (
              <form
                className="space-y-2"
                onSubmit={(e) => {
                  e.preventDefault();
                  postReply(root.id);
                }}
              >
                <label className="block text-xs text-muted" htmlFor={`docx-reply-${root.id}`}>
                  Reply text
                </label>
                <textarea
                  id={`docx-reply-${root.id}`}
                  className={railFieldClass}
                  rows={2}
                  value={replyDraft}
                  onChange={(e) => setReplyDraft(e.target.value)}
                />
                <div className="flex gap-2">
                  <button type="submit" className={railPrimaryButtonClass}>
                    Post reply
                  </button>
                  <button
                    type="button"
                    className={railButtonClass}
                    onClick={() => {
                      setReplyingTo(null);
                      setReplyDraft("");
                    }}
                  >
                    Cancel
                  </button>
                </div>
              </form>
            )}
          </li>
        ))}
      </ol>
    </div>
  );
}

function CommentBody({ comment }: { comment: Comment }) {
  const when = comment.date ? formatDate(comment.date) : "";
  const text = getCommentText(comment.content);
  return (
    <div className="space-y-1">
      <div className={railMetaClass}>
        {comment.author || "Unknown author"}
        {when ? ` · ${when}` : ""}
        {comment.done ? " · Resolved" : ""}
      </div>
      {text && <p className="whitespace-pre-wrap text-sm leading-5 text-paper">{text}</p>}
    </div>
  );
}
