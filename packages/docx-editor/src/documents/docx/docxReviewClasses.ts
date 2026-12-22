// Shared classes for the DOCX review rail. Colours come from the theme tokens the app already
// defines (panel-2, line, paper, muted, copper); nothing is hard-coded.

export const railClass =
  "flex h-full w-80 max-w-[45%] flex-shrink-0 flex-col overflow-hidden border-l border-line bg-panel-2 text-sm text-paper";

export const railHeadClass = "flex items-center justify-between gap-2 border-b border-line px-3 py-2";

export const railTitleClass = "text-chrome-xs uppercase tracking-wide text-copper-hi";

export const railBodyClass = "flex-1 min-h-0 overflow-auto px-3 py-3 space-y-3";

export const railNoteClass = "text-xs leading-5 text-muted";

export const railErrorClass = "text-xs leading-5 text-copper-hi";

export const railEmptyClass = "text-xs leading-5 text-muted-2";

export const railButtonClass =
  "rounded border border-line px-2 py-1 text-xs text-paper hover:border-copper/60 focus-visible:outline focus-visible:outline-2 focus-visible:outline-copper disabled:cursor-not-allowed disabled:opacity-40";

export const railPrimaryButtonClass =
  "rounded border border-copper/60 bg-copper/15 px-2 py-1 text-xs text-paper hover:bg-copper/25 focus-visible:outline focus-visible:outline-2 focus-visible:outline-copper disabled:cursor-not-allowed disabled:opacity-40";

export const railFieldClass =
  "w-full rounded border border-line bg-panel px-2 py-1 text-sm text-paper placeholder:text-muted-2 focus-visible:outline focus-visible:outline-2 focus-visible:outline-copper";

export const railCardClass = "rounded border border-line bg-panel px-3 py-2 space-y-2";

export const railMetaClass = "text-chrome-xs uppercase tracking-wide text-muted-2";

export const railQuoteClass = "border-l-2 border-copper/50 pl-2 text-xs leading-5 text-muted";
