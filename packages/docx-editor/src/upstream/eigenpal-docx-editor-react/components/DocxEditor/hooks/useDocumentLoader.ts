import { markLoaded } from '../loadedDocuments';
import { useCallback, useEffect, useRef } from 'react';
import type { Document } from '@eigenpal/docx-editor-core/types/document';
import type { Comment } from '@eigenpal/docx-editor-core/types/content';
import { parseDocx } from '@eigenpal/docx-editor-core/docx';
import { DocumentAgent } from '../../../coreAgent';
import { loadDocumentFonts, type DocxInput } from '../../../coreUtils';
import type { PagedEditorRef } from '../PagedEditor';
import { bumpNextCommentIdAbove } from '../commentFactories';

/**
 * Document lifecycle: load buffer / pre-parsed doc, keep the agent in
 * sync with the latest doc, react to `documentBuffer` / `document` prop
 * changes, and extract any baked-in comments from the document model on
 * initial load.
 *
 * State reset across the editor on a fresh load is heavy (~10 distinct
 * state setters across multiple hooks), so the parent assembles a
 * single `resetForNewDocument` callback and threads it in.
 */
export function useDocumentLoader({
  documentBuffer,
  initialDocument,
  externalContent,
  history,
  agentRef,
  pagedEditorRef,
  setLoadingState,
  setComments,
  setShowCommentsSidebar,
  onError,
  resetForNewDocument,
  commentsLoadedRef,
  noteMarkedComments,
}: {
  documentBuffer: DocxInput | null | undefined;
  initialDocument: Document | null | undefined;
  externalContent: boolean | undefined;
  history: { state: Document | null; reset: (doc: Document) => void };
  agentRef: React.RefObject<DocumentAgent | null>;
  pagedEditorRef: React.RefObject<PagedEditorRef | null>;
  // The full EditorState shape lives in the parent; we only need to flip
  // `isLoading` and `parseError`, so the parent exposes a focused callback.
  setLoadingState: (state: { isLoading: boolean; parseError: string | null }) => void;
  setComments: React.Dispatch<React.SetStateAction<Comment[]>>;
  setShowCommentsSidebar: React.Dispatch<React.SetStateAction<boolean>>;
  onError: ((error: Error) => void) | undefined;
  resetForNewDocument: () => void;
  // `resetForNewDocument` (declared earlier in the parent) needs to clear
  // this ref on every load. Lifted out of the hook for that reason.
  commentsLoadedRef: React.RefObject<boolean>;
  noteMarkedComments: (doc: Document) => void;
}) {
  // Monotonically increasing generation counter so a late `parseDocx`
  // result doesn't overwrite a newer load that started while we were
  // parsing.
  const loadGenerationRef = useRef(0);
  // Whether the document on screen was opened through the editor, not handed over in the props. The
  // host then learns the file's own comments even when there are none; a document from the props
  // comes with the host's list, which a load must not empty.
  const openedHereRef = useRef(false);

  const loadParsedDocument = useCallback(
    (doc: Document, openedHere: boolean) => {
      openedHereRef.current = openedHere;
      // A document set directly ends any load still parsing: its late result must not replace this one.
      loadGenerationRef.current += 1;
      resetForNewDocument();
      markLoaded(doc);
      history.reset(doc);
      setLoadingState({ isLoading: false, parseError: null });
      loadDocumentFonts(doc).catch((err) => {
        console.warn('Failed to load document fonts:', err);
      });
    },
    [resetForNewDocument, history, setLoadingState]
  );

  const loadBuffer = useCallback(
    async (buffer: DocxInput, openedHere: boolean): Promise<boolean> => {
      const generation = ++loadGenerationRef.current;
      resetForNewDocument();
      setLoadingState({ isLoading: true, parseError: null });
      try {
        const doc = await parseDocx(buffer);
        if (loadGenerationRef.current !== generation) return false;
        loadParsedDocument(doc, openedHere);
        return true;
      } catch (error) {
        if (loadGenerationRef.current !== generation) return false;
        const message = error instanceof Error ? error.message : 'Failed to parse document';
        setLoadingState({ isLoading: false, parseError: message });
        onError?.(error instanceof Error ? error : new Error(message));
        return false;
      }
    },
    [resetForNewDocument, loadParsedDocument, onError, setLoadingState]
  );

  // React to documentBuffer / document prop changes.
  useEffect(() => {
    // External-content mode: the caller (e.g. ySyncPlugin) populates PM
    // directly — skip the load.
    if (externalContent) return;

    if (!documentBuffer) {
      if (initialDocument) {
        loadParsedDocument(initialDocument, false);
      }
      return;
    }

    loadBuffer(documentBuffer, false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [documentBuffer, initialDocument, externalContent]);

  // Keep the DocumentAgent in sync with the latest history state.
  useEffect(() => {
    if (history.state) {
      agentRef.current = new DocumentAgent(history.state);
    } else {
      agentRef.current = null;
    }
  }, [history.state, agentRef]);

  // Extract any baked-in comments from the document model on first load.
  // Bumps the shared comment/revision ID counter above all loaded IDs so new
  // comments and tracked changes don't collide with existing ones (they
  // share the OOXML ID space).
  useEffect(() => {
    if (commentsLoadedRef.current) return;
    const doc = history.state;
    if (!doc) return;
    // Only the first document after a load holds the file's own comments. Later ones hold the list
    // as it was last saved, which must not replace the live one.
    commentsLoadedRef.current = true;
    noteMarkedComments(doc);
    const bodyComments = doc.package?.document?.comments ?? [];
    if (bodyComments.length > 0) {
      setComments(bodyComments);
      setShowCommentsSidebar(true);
    } else if (openedHereRef.current) {
      setComments((prev) => (prev.length > 0 ? [] : prev));
    }
    // Revision ids of tracked changes share this id space, so the counter moves past them
    // even when the file has no comments.
    let maxId = bodyComments.reduce((max, c) => Math.max(max, c.id), 0);
    const view = pagedEditorRef.current?.getView();
    if (view) {
      view.state.doc.descendants((node) => {
        for (const mark of node.marks) {
          if (mark.attrs.revisionId != null) {
            maxId = Math.max(maxId, mark.attrs.revisionId as number);
          }
        }
      });
    }
    bumpNextCommentIdAbove(maxId);
  }, [
    history.state,
    pagedEditorRef,
    setComments,
    setShowCommentsSidebar,
    commentsLoadedRef,
    noteMarkedComments,
  ]);

  return {
    loadParsedDocument: useCallback(
      (doc: Document) => loadParsedDocument(doc, true),
      [loadParsedDocument]
    ),
    loadBuffer: useCallback((buffer: DocxInput) => loadBuffer(buffer, true), [loadBuffer]),
  };
}
