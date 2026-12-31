import { useCallback, useRef } from 'react';
import type { Comment } from '@eigenpal/docx-editor-core/types/content';
import type { Document } from '@eigenpal/docx-editor-core/types/document';
import { DocumentAgent } from '../../../coreAgent';
import {
  injectReplyRangeMarkers,
  injectTCReplyRangeMarkers,
} from '@eigenpal/docx-editor-core/docx';
import {
  getChangedParagraphIds,
  hasStructuralChanges,
  hasUntrackedChanges,
  clearTrackedChanges,
} from '@eigenpal/docx-editor-core/prosemirror/extensions';
import { readDocxFileFromInput, type DocxInput } from '../../../coreUtils';
import type { EditorView } from 'prosemirror-view';
import type { PagedEditorRef } from '../PagedEditor';
import { defineNewLists, type NewLists } from '../newLists';
import { emptyComments } from '../emptyComments';
import { revisionParentOf } from '../commentFactories';
import { restoreCommentPlaces, type CommentPlaces } from '../commentPlaces';

/**
 * File-IO surface of the editor: save (to buffer), download, print, open
 * a DOCX from disk, insert an image from disk. The two file <input> refs
 * live here too because they're hidden inputs whose `click()` is wrapped
 * by the trigger callbacks.
 *
 * `getActiveEditorView` and `focusActiveEditor` come from the parent
 * because they switch targets when the header/footer editor is active.
 */
export function useFileIO({
  documentRef,
  commitHeaderFooterRef,
  structureVersionRef,
  pagedEditorRef,
  containerRef,
  comments,
  commentPlacesRef,
  hadCommentsRef,
  newListsRef,
  documentName,
  onSave,
  onError,
  onPrint,
  onDocumentNameChange,
  loadBuffer,
  getActiveEditorView,
  focusActiveEditor,
}: {
  /** The document with every edit so far. */
  documentRef: React.RefObject<Document | null>;
  /** Puts the text of an open header or footer into the document. */
  commitHeaderFooterRef: React.RefObject<() => void>;
  /** Rises with every edit outside the body text. */
  structureVersionRef: React.RefObject<number>;
  pagedEditorRef: React.RefObject<PagedEditorRef | null>;
  containerRef: React.RefObject<HTMLDivElement | null>;
  comments: Comment[];
  commentPlacesRef: React.RefObject<CommentPlaces>;
  /** Whether a comment was listed since the file was loaded. */
  hadCommentsRef: React.RefObject<boolean>;
  newListsRef: React.RefObject<NewLists>;
  documentName: string | undefined;
  onSave: ((buffer: ArrayBuffer) => void) | undefined;
  onError: ((error: Error) => void) | undefined;
  onPrint: (() => void) | undefined;
  onDocumentNameChange: ((name: string) => void) | undefined;
  /** Resolves true only when the buffer became the open document. */
  loadBuffer: (buffer: DocxInput) => Promise<boolean>;
  getActiveEditorView: () => EditorView | null | undefined;
  focusActiveEditor: () => void;
}) {
  const imageInputRef = useRef<HTMLInputElement>(null);
  const docxInputRef = useRef<HTMLInputElement>(null);
  const savedStructureVersionRef = useRef(structureVersionRef.current);

  const handleSave = useCallback(
    async (options?: { selective?: boolean }): Promise<ArrayBuffer | null> => {
      if (!documentRef.current) return null;

      try {
        commitHeaderFooterRef.current();
        const agentDoc = documentRef.current;
        const agent = new DocumentAgent(agentDoc);
        const { originalBuffer } = agentDoc;
        const structureVersion = structureVersionRef.current;

        // Get the document from the PM editor state — this runs fromProseDoc which
        // converts PM comment marks into commentRangeStart/End in the document body.
        // The agent's internal document has the original parsed content and won't
        // include markers for newly added comments.
        const pmDoc = pagedEditorRef.current?.getDocument();
        if (pmDoc?.package?.document) {
          agentDoc.package.document.content = pmDoc.package.document.content;
        }

        // Sync React comments state (including new replies) back to the document model
        agentDoc.package.document.comments = comments;

        // Before the replies, which are put beside what they answer.
        restoreCommentPlaces(
          agentDoc.package.document.content,
          commentPlacesRef.current,
          new Set(
            comments
              .filter((c) => c.parentId == null && revisionParentOf(c) == null)
              .map((c) => c.id)
          )
        );

        // Inject commentRangeStart/End for reply comments that share the parent's range.
        // Pages/Word require every comment (including replies) to have range markers in document.xml.
        injectReplyRangeMarkers(agentDoc.package.document.content, comments);
        // Also inject range markers for comments that reply to tracked changes.
        // The engine reads the revision from `parentId` here.
        injectTCReplyRangeMarkers(
          agentDoc.package.document.content,
          comments.flatMap((c) => {
            const revisionId = revisionParentOf(c);
            return revisionId == null ? [] : [{ ...c, parentId: revisionId }];
          })
        );

        // Build selective save options from change tracker state
        const useSelective = options?.selective !== false;
        const view = pagedEditorRef.current?.getView();
        const savedBody = view?.state.doc;
        let selectiveOptions: Parameters<typeof agent.toBuffer>[0] = undefined;

        if (useSelective && view) {
          const editorState = view.state;
          // Force full repack if any reply comments exist (both comment replies and
          // tracked-change replies need range markers injected into document.xml,
          // which selective save can't handle since the affected paragraphs may not
          // be in changedParaIds)
          const hasInjectedReplies = comments.some(
            (c) => c.parentId != null || revisionParentOf(c) != null
          );
          selectiveOptions = {
            selective: {
              changedParaIds: getChangedParagraphIds(editorState),
              structuralChange:
                hasStructuralChanges(editorState) ||
                hasInjectedReplies ||
                structureVersion !== savedStructureVersionRef.current,
              hasUntrackedChanges: hasUntrackedChanges(editorState),
            },
          };
        }

        let buffer = await defineNewLists(
          await agent.toBuffer(selectiveOptions),
          newListsRef.current
        );
        if (comments.length === 0 && hadCommentsRef.current) buffer = await emptyComments(buffer);

        // The engine keeps the new bytes on the document it saved. An edit made meanwhile has its
        // own copy of that document, which must not be written into the older bytes next time.
        const latest = documentRef.current;
        if (latest && latest.originalBuffer === originalBuffer) {
          latest.originalBuffer = agentDoc.originalBuffer;
        }
        savedStructureVersionRef.current = structureVersion;
        // The changes stay listed when the text was edited meanwhile: the next save needs them.
        if (view && !view.isDestroyed && view.state.doc === savedBody) {
          view.dispatch(clearTrackedChanges(view.state));
        }

        onSave?.(buffer);
        return buffer;
      } catch (error) {
        onError?.(error instanceof Error ? error : new Error('Failed to save document'));
        return null;
      }
    },
    [
      documentRef,
      commitHeaderFooterRef,
      structureVersionRef,
      pagedEditorRef,
      newListsRef,
      comments,
      commentPlacesRef,
      hadCommentsRef,
      onSave,
      onError,
    ]
  );

  const handleDirectPrint = useCallback(() => {
    // Find the pages container and clone its content into a clean print window
    const pagesEl = containerRef.current?.querySelector('.paged-editor__pages');
    if (!pagesEl) {
      window.print();
      onPrint?.();
      return;
    }

    const printWindow = window.open('', '_blank');
    if (!printWindow) {
      // Popup blocked — fall back to window.print()
      window.print();
      onPrint?.();
      return;
    }

    // Collect all @font-face rules from the current page
    const fontFaceRules: string[] = [];
    for (const sheet of Array.from(document.styleSheets)) {
      try {
        for (const rule of Array.from(sheet.cssRules)) {
          if (rule instanceof CSSFontFaceRule) {
            fontFaceRules.push(rule.cssText);
          }
        }
      } catch {
        // Cross-origin stylesheets can't be read — skip
      }
    }

    // Clone pages and remove transforms/shadows
    const pagesClone = pagesEl.cloneNode(true) as HTMLElement;
    pagesClone.style.cssText = 'display: block; margin: 0; padding: 0;';
    for (const page of Array.from(pagesClone.querySelectorAll('.layout-page'))) {
      const el = page as HTMLElement;
      el.style.boxShadow = 'none';
      el.style.margin = '0';
    }

    printWindow.document.write(`<!DOCTYPE html>
<html><head><title>Print</title>
<style>
${fontFaceRules.join('\n')}
* { margin: 0; padding: 0; }
body { background: white; }
.layout-page { break-after: page; }
.layout-page:last-child { break-after: auto; }
@page { margin: 0; size: auto; }
</style>
</head><body>${pagesClone.outerHTML}</body></html>`);
    printWindow.document.close();

    // Wait for fonts/images then print
    printWindow.onload = () => {
      printWindow.print();
      printWindow.close();
    };

    // Fallback if onload doesn't fire (some browsers)
    setTimeout(() => {
      if (!printWindow.closed) {
        printWindow.print();
        printWindow.close();
      }
    }, 1000);

    onPrint?.();
  }, [containerRef, onPrint]);

  const handleDownloadDocument = useCallback(async () => {
    const buffer = await handleSave();
    if (!buffer) return;
    const blob = new Blob([buffer], {
      type: 'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
    });
    const url = URL.createObjectURL(blob);
    const a = window.document.createElement('a');
    a.href = url;
    a.download = `${(documentName?.trim() || 'document').replace(/\.docx$/i, '')}.docx`;
    a.click();
    // Defer revoke so Safari has time to start the download.
    setTimeout(() => URL.revokeObjectURL(url), 0);
  }, [handleSave, documentName]);

  const handleOpenDocument = useCallback(() => {
    docxInputRef.current?.click();
  }, []);

  const handleDocxFileChange = useCallback(
    async (event: React.ChangeEvent<HTMLInputElement>) => {
      try {
        const result = await readDocxFileFromInput(event.nativeEvent);
        if (!result) return;
        const opened = await loadBuffer(result.buffer);
        if (opened) onDocumentNameChange?.(result.name);
      } catch (error) {
        onError?.(error instanceof Error ? error : new Error('Failed to open document'));
      }
    },
    [loadBuffer, onDocumentNameChange, onError]
  );

  const handleInsertImageClick = useCallback(() => {
    imageInputRef.current?.click();
  }, []);

  const handleImageFileChange = useCallback(
    (e: React.ChangeEvent<HTMLInputElement>) => {
      const file = e.target.files?.[0];
      if (!file) return;

      const view = getActiveEditorView();
      if (!view) return;

      const reader = new FileReader();
      reader.onload = () => {
        const dataUrl = reader.result as string;

        const img = new Image();
        img.onload = () => {
          let width = img.naturalWidth;
          let height = img.naturalHeight;

          // Constrain to reasonable max width (content area of US Letter page at 96dpi)
          const maxWidth = 612; // ~6.375 inches
          if (width > maxWidth) {
            const scale = maxWidth / width;
            width = maxWidth;
            height = Math.round(height * scale);
          }

          const rId = `rId_img_${Date.now()}`;
          const imageNode = view.state.schema.nodes.image.create({
            src: dataUrl,
            alt: file.name,
            width,
            height,
            rId,
            wrapType: 'inline',
            displayMode: 'inline',
          });

          const { from } = view.state.selection;
          const tr = view.state.tr.insert(from, imageNode);
          view.dispatch(tr.scrollIntoView());
          focusActiveEditor();
        };
        img.src = dataUrl;
      };
      reader.readAsDataURL(file);

      // Reset the input so the same file can be selected again
      e.target.value = '';
    },
    [getActiveEditorView, focusActiveEditor]
  );

  return {
    imageInputRef,
    docxInputRef,
    handleSave,
    handleDirectPrint,
    handleDownloadDocument,
    handleOpenDocument,
    handleDocxFileChange,
    handleInsertImageClick,
    handleImageFileChange,
  };
}
