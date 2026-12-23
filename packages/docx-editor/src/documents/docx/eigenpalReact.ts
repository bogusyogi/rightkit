// The editor's React adapter is this package's own patched copy of @eigenpal/docx-editor-react
// (see src/upstream/eigenpal-docx-editor-react/UPSTREAM.md), which has the host-owned toolbar.
import { lazy, type ForwardRefExoticComponent, type ReactNode, type RefAttributes } from "react";
import type {
  DocxEditorProps,
  DocxEditorRef,
  DocxHostToolbarContext,
  EditorMode,
} from "../../upstream/eigenpal-docx-editor-react/hostToolbar.js";
import type { FormattingAction, SelectionFormatting } from "../../upstream/eigenpal-docx-editor-react/components/Toolbar.js";
import type { ListState } from "@eigenpal/docx-editor-core/utils/listState";

export type { DocxEditorProps, DocxEditorRef, DocxHostToolbarContext, EditorMode };

/** The toolbar context's selection and command types, as the adapter declares them. */
export type { FormattingAction, SelectionFormatting };
export type DocxListState = ListState;

// Loaded on first render (render it inside <Suspense>): the editor package imports its stylesheets from JS, which only a
// bundler can load, so importing this package (plain Node, a host's module graph before render) must not pull it in.
// React.lazy forwards the ref to the resolved forwardRef component.
export const DocxEditor = lazy(() =>
  import("../../upstream/eigenpal-docx-editor-react/hostToolbar.js").then((m) => ({ default: m.DocxEditor })),
) as unknown as ForwardRefExoticComponent<DocxEditorProps & RefAttributes<DocxEditorRef>>;
