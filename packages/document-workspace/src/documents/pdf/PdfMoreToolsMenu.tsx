// "More tools" for the PDF toolbar: the tools that open a right-hand panel and write or reshape the
// file. Items that do not apply to this file are not shown (no fields, no page without text).

import { Dropdown, Item } from "@rightkit/document-core/documents/toolbarPrimitives";
import { PDF_SIDE_PANEL_TITLE, type PdfSidePanelKind } from "./PdfSidePanel.js";

export interface PdfMoreToolsMenuProps {
  /** Whether the file has fillable form fields. */
  hasFormFields: boolean;
  /** Whether the current page has no recognised or embedded text (a scanned page). */
  currentPageScanned: boolean;
  onOpen: (kind: PdfSidePanelKind) => void;
}

export function PdfMoreToolsMenu({
  hasFormFields,
  currentPageScanned,
  onOpen,
}: PdfMoreToolsMenuProps) {
  const kinds: PdfSidePanelKind[] = ["pages", "crop", "redact"];
  if (hasFormFields) kinds.push("forms");
  if (currentPageScanned) kinds.push("searchable");
  return (
    <Dropdown label="More" title="More tools" minWidth={64} panelWidth={176}>
      {(close) =>
        kinds.map((kind) => (
          <Item
            key={kind}
            onRun={() => {
              onOpen(kind);
              close();
            }}
          >
            {PDF_SIDE_PANEL_TITLE[kind]}…
          </Item>
        ))
      }
    </Dropdown>
  );
}
