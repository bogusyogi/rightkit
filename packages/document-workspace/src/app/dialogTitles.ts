import { baseName, type LoadedDocument } from "@rightkit/document-core/documents/types";

/** The title the single-close confirm shows, also for a tab that is already gone. */
export function closeConfirmTitle(
  openDocs: LoadedDocument[],
  titleFor: (doc: LoadedDocument) => string,
  path: string,
): string {
  return titleFor(
    openDocs.find((d) => d.path === path) ?? {
      path,
      displayName: "",
      format: "txt",
      content: "",
    },
  );
}

/** The names the close-all confirm lists. */
export function closeAllDirtyNames(
  openDocs: LoadedDocument[],
  titleFor: (doc: LoadedDocument) => string,
  paths: string[],
): string[] {
  return paths.map(
    (p) =>
      titleFor(
        openDocs.find((d) => d.path === p) ?? {
          path: p,
          displayName: baseName(p),
          format: "txt",
          content: "",
        },
      ) || baseName(p),
  );
}
