import { useCallback, useMemo, useState } from 'react';
import type { Document, SectionProperties } from '@eigenpal/docx-editor-core/types/document';
import {
  setIndentLeft,
  setIndentRight,
  setIndentFirstLine,
  removeTabStop,
} from '@eigenpal/docx-editor-core/prosemirror/commands';
import type { EditorView } from 'prosemirror-view';
import type { Node as PMNode } from 'prosemirror-model';
import { closeHistory } from 'prosemirror-history';
import { DocumentStep } from '../documentStep';
import { COMMITS_EDIT } from '../HiddenProseMirror';

/** A section break that carries no properties of its own. */
const NO_PROPERTIES: SectionProperties = {};

/** The section the cursor is in: the paragraph that ends it, or null for the document's last one. */
function sectionAtCursor(view: EditorView) {
  const { doc, selection } = view.state;
  let index = 0;
  let found: { pos: number; node: PMNode; index: number } | null = null;
  doc.forEach((node, pos) => {
    if (found || !(node.attrs._sectionProperties || node.attrs.sectionBreakType)) return;
    if (pos + node.nodeSize > selection.from) found = { pos, node, index };
    else index += 1;
  });
  return found as { pos: number; node: PMNode; index: number } | null;
}

/**
 * Page setup + ruler controls: page-level margin handlers (header/footer
 * page setup dialog + drag in the rulers), paragraph indent handlers, and
 * tab-stop removal. Margin changes go through `pushDocument` so
 * they land in the undo/redo history; indent and tab-stop changes
 * dispatch through the active editor view.
 */
export function usePageSetupControls({
  document,
  readOnly,
  pushDocument,
  getActiveEditorView,
  getBodyView,
}: {
  document: Document | null;
  readOnly: boolean;
  pushDocument: (doc: Document) => void;
  getActiveEditorView: () => EditorView | null | undefined;
  getBodyView: () => EditorView | null | undefined;
}) {
  const [showPageSetup, setShowPageSetup] = useState(false);
  const handleOpenPageSetup = useCallback(() => setShowPageSetup(true), []);

  const openView = showPageSetup ? getBodyView() : null;
  const openSection = openView ? sectionAtCursor(openView) : null;
  const pageSetupProps: SectionProperties | undefined = openSection
    ? (openSection.node.attrs._sectionProperties ?? NO_PROPERTIES)
    : document?.package.document?.finalSectionProperties;

  const createMarginHandler = useCallback(
    (property: 'marginLeft' | 'marginRight' | 'marginTop' | 'marginBottom') =>
      (marginTwips: number) => {
        if (!document || readOnly) return;
        const newDoc = {
          ...document,
          package: {
            ...document.package,
            document: {
              ...document.package.document,
              finalSectionProperties: {
                ...document.package.document.finalSectionProperties,
                [property]: marginTwips,
              },
            },
          },
        };
        pushDocument(newDoc);
      },
    [document, readOnly, pushDocument]
  );

  const handleLeftMarginChange = useMemo(
    () => createMarginHandler('marginLeft'),
    [createMarginHandler]
  );
  const handleRightMarginChange = useMemo(
    () => createMarginHandler('marginRight'),
    [createMarginHandler]
  );
  const handleTopMarginChange = useMemo(
    () => createMarginHandler('marginTop'),
    [createMarginHandler]
  );
  const handleBottomMarginChange = useMemo(
    () => createMarginHandler('marginBottom'),
    [createMarginHandler]
  );

  const handlePageSetupApply = useCallback(
    (props: Partial<SectionProperties>) => {
      if (!document || readOnly) return;
      const view = getBodyView();
      const section = view ? sectionAtCursor(view) : null;
      if (view && section) {
        // An earlier section's properties live on the paragraph that ends it.
        const tr = view.state.tr.setNodeMarkup(section.pos, undefined, {
          ...section.node.attrs,
          _sectionProperties: { ...section.node.attrs._sectionProperties, ...props },
        });
        const sections = document.package.document.sections?.map((s, i) =>
          i === section.index ? { ...s, properties: { ...s.properties, ...props } } : s
        );
        if (sections) {
          const body = { ...document.package.document, sections };
          const next = { ...document, package: { ...document.package, document: body } };
          tr.step(DocumentStep.between(document, next));
        }
        view.dispatch(closeHistory(tr).setMeta(COMMITS_EDIT, true));
        // The dialog is gone: undo must find the editor under the cursor. An open header keeps it.
        if (getActiveEditorView() === view) view.focus();
        return;
      }
      const newDoc = {
        ...document,
        package: {
          ...document.package,
          document: {
            ...document.package.document,
            finalSectionProperties: {
              ...document.package.document.finalSectionProperties,
              ...props,
            },
          },
        },
      };
      pushDocument(newDoc);
    },
    [document, readOnly, pushDocument, getBodyView, getActiveEditorView]
  );

  const handleIndentLeftChange = useCallback(
    (twips: number) => {
      const view = getActiveEditorView();
      if (!view) return;
      setIndentLeft(twips)(view.state, view.dispatch);
    },
    [getActiveEditorView]
  );

  const handleIndentRightChange = useCallback(
    (twips: number) => {
      const view = getActiveEditorView();
      if (!view) return;
      setIndentRight(twips)(view.state, view.dispatch);
    },
    [getActiveEditorView]
  );

  const handleFirstLineIndentChange = useCallback(
    (twips: number) => {
      const view = getActiveEditorView();
      if (!view) return;
      // Negative twips encode a hanging indent.
      if (twips < 0) {
        setIndentFirstLine(-twips, true)(view.state, view.dispatch);
      } else {
        setIndentFirstLine(twips, false)(view.state, view.dispatch);
      }
    },
    [getActiveEditorView]
  );

  const handleTabStopRemove = useCallback(
    (positionTwips: number) => {
      const view = getActiveEditorView();
      if (!view) return;
      removeTabStop(positionTwips)(view.state, view.dispatch);
    },
    [getActiveEditorView]
  );

  return {
    showPageSetup,
    setShowPageSetup,
    pageSetupProps,
    handleOpenPageSetup,
    handleLeftMarginChange,
    handleRightMarginChange,
    handleTopMarginChange,
    handleBottomMarginChange,
    handlePageSetupApply,
    handleIndentLeftChange,
    handleIndentRightChange,
    handleFirstLineIndentChange,
    handleTabStopRemove,
  };
}
