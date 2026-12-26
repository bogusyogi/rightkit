import type { ReferenceObject } from "@rightkit/agent-ui-core/lib/types/references";

export type ReferenceIconName =
  | "image"
  | "link"
  | "file"
  | "document"
  | "package"
  | "diff"
  | "github"
  | "skill"
  | "attachment";

export function referenceIconName(kind: string): ReferenceIconName {
  switch (kind) {
    case "image":
      return "image";
    case "external_link":
      return "link";
    case "workspace_file":
      return "file";
    case "generated_document":
      return "document";
    case "artifact":
      return "package";
    case "change_set":
      return "diff";
    case "repository":
      return "github";
    case "skill":
      return "skill";
    default:
      return "attachment";
  }
}

export function referenceHumanSize(bytes: number | undefined): string | null {
  if (bytes === undefined || bytes === null || Number.isNaN(bytes)) return null;
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / 1024 / 1024).toFixed(1)} MB`;
  return `${(bytes / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

/** Only web (and, for plain links, mail) schemes may be followed for external references. */
export function isSafeLinkDestination(reference: ReferenceObject): boolean {
  if (reference.kind !== "external_link" && reference.kind !== "repository") return true;
  try {
    const protocol = new URL(reference.destination).protocol;
    return reference.kind === "repository"
      ? protocol === "https:" || protocol === "http:"
      : protocol === "https:" || protocol === "http:" || protocol === "mailto:";
  } catch {
    return false;
  }
}

export type ReferencePresentation =
  | { kind: "error" | "unsafe" | "external" | "skill" | "plain" }
  | { kind: "action"; action: "preview" | "open" };

/** How a reference may be shown. An error or an unsafe scheme comes before every clickable form. */
export function referencePresentation(reference: ReferenceObject, hasHandler: boolean): ReferencePresentation {
  if (reference.error) return { kind: "error" };
  if (!isSafeLinkDestination(reference)) return { kind: "unsafe" };
  if ((reference.kind === "external_link" || reference.kind === "repository") && !hasHandler) return { kind: "external" };
  if (reference.kind === "skill") return { kind: "skill" };
  if (hasHandler && reference.actions?.includes("preview")) return { kind: "action", action: "preview" };
  if (hasHandler && reference.actions?.includes("open")) return { kind: "action", action: "open" };
  return { kind: "plain" };
}

/** What a reference is called: its file name, else where it points. */
export function referenceDisplayName(reference: ReferenceObject): string {
  return reference.filename ?? reference.destination;
}
