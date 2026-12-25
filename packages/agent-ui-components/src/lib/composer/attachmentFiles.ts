import type { Attachment } from "@rightkit/agent-ui-core/lib/daemon/config-host";
import { dataUrl } from "@rightkit/agent-ui-core/lib/utils";
import type { ReferenceObject } from "@rightkit/agent-ui-core/lib/types/references";
import { useReferenceStore } from "@rightkit/agent-ui-core/state/referenceStore";

export const ACCEPTED_IMAGE_TYPES = ["image/png", "image/jpeg", "image/gif", "image/webp"];
export const ACCEPTED_AUDIO_TYPES = ["audio/mpeg", "audio/wav", "audio/ogg", "audio/webm", "audio/mp3", "audio/flac"];
export const ACCEPTED_VIDEO_TYPES = ["video/mp4", "video/webm", "video/ogg", "video/quicktime", "video/x-msvideo"];
export const ACCEPTED_FILE_TYPES = ["text/plain", "application/pdf", "application/json", "text/markdown", "text/csv"];
export const ACCEPTED_MEDIA_TYPES: readonly string[] = [
  ...ACCEPTED_IMAGE_TYPES,
  ...ACCEPTED_AUDIO_TYPES,
  ...ACCEPTED_VIDEO_TYPES,
  ...ACCEPTED_FILE_TYPES,
];
export const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;
export const MAX_ATTACHMENTS = 8;

export function isAcceptedMediaType(mime: string): boolean {
  if (ACCEPTED_MEDIA_TYPES.includes(mime)) return true;
  if (mime.startsWith("audio/") || mime.startsWith("video/") || mime.startsWith("image/"))
    return true;
  return false;
}

export function validateAttachment(file: File): string | null {
  if (!isAcceptedMediaType(file.type)) return `Unsupported type: ${file.type || "unknown"}`;
  if (file.size > MAX_ATTACHMENT_BYTES)
    return `File too large: ${file.size} > ${MAX_ATTACHMENT_BYTES}`;
  return null;
}

function readFileBase64(file: File): Promise<string | null> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      const dataUrl = String(reader.result ?? "");
      resolve(dataUrl.split(",", 2)[1] || null);
    };
    reader.onerror = reject;
    reader.readAsDataURL(file);
  });
}

async function fileToAttachment(file: File): Promise<Attachment | null> {
  if (!file.type.startsWith("image/")) return null;
  const base64 = await readFileBase64(file);
  if (!base64) return null;
  return {
    type: "image",
    data: base64,
    mimeType: file.type,
    id: crypto.randomUUID(),
    filename: file.name,
    sizeBytes: file.size,
  };
}

function newAttachmentId(): string {
  return typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : `attachment-${Date.now()}-${Math.random().toString(36).slice(2)}`;
}

export function stagedImageReference(attachment: {
  id: string;
  name: string;
  mimeType: string;
  size: number;
  data?: string;
}): ReferenceObject {
  return {
    id: attachment.id,
    kind: "image",
    destination: `attachment://${attachment.id}/${encodeURIComponent(attachment.name)}`,
    mime: attachment.mimeType,
    filename: attachment.name,
    sizeBytes: attachment.size,
    provenance: {
      source: "composer.attachment",
      createdAt: new Date().toISOString(),
      trust: "user",
    },
    actions: ["remove", "preview"],
    previewUrl: attachment.data ? dataUrl(attachment.mimeType, attachment.data) : undefined,
  };
}

/**
 * Turns picked files into references (and image attachments), up to the free slots. A file that is
 * rejected or cannot be read is left out.
 */
export async function addAttachmentFiles(
  files: FileList | readonly File[],
  attachedCount: number,
  addAttachments: (attachments: Attachment[]) => void,
): Promise<void> {
  const toProcess = Array.from(files).slice(0, Math.max(0, MAX_ATTACHMENTS - attachedCount));
  const converted = await Promise.all(
    toProcess.map(async (file) => {
      try {
        if (validateAttachment(file)) return null;
        const imageAttachment = await fileToAttachment(file);
        const base64 = imageAttachment?.data ?? (await readFileBase64(file));
        if (!base64) return null;
        const id = newAttachmentId();
        const enriched: Attachment | null = imageAttachment
          ? { ...imageAttachment, id, filename: file.name, sizeBytes: file.size }
          : null;
        const kind = file.type.startsWith("image/")
          ? "image"
          : file.type.startsWith("audio/")
            ? "audio"
            : file.type.startsWith("video/")
              ? "video"
              : "workspace_file";
        const ref: ReferenceObject = {
          id,
          kind,
          destination: `attachment://${id}/${encodeURIComponent(file.name)}`,
          mime: file.type,
          filename: file.name,
          sizeBytes: file.size,
          provenance: {
            source: "composer.attachment",
            createdAt: new Date().toISOString(),
            trust: "user",
          },
          actions: ["remove", "preview"],
          previewUrl: dataUrl(file.type, base64),
        };
        return { attachment: enriched, ref };
      } catch {
        return null;
      }
    }),
  );
  const valid = converted.filter(
    (value): value is { attachment: Attachment | null; ref: ReferenceObject } => value !== null,
  );
  const imageAttachments = valid.flatMap((v) => (v.attachment ? [v.attachment] : []));
  if (imageAttachments.length > 0) addAttachments(imageAttachments);
  if (valid.length > 0) {
    useReferenceStore.getState().addReferences(valid.map((v) => v.ref));
  }
}

export type MediaPreviewKind = "image" | "audio" | "video" | "file";

export function getMediaPreviewKind(mime: string): MediaPreviewKind {
  if (mime.startsWith("image/")) return "image";
  if (mime.startsWith("audio/")) return "audio";
  if (mime.startsWith("video/")) return "video";
  return "file";
}

export function formatAttachmentSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** A paste carrying an image file goes to staging; anything else goes to the host. */
export function routeComposerPaste<E extends { clipboardData: DataTransfer }>(
  event: E,
  stageImages: (event: E) => void,
  otherwise: (event: E) => void,
) {
  const hasImage = Array.from(event.clipboardData.items).some(
    (item) => item.kind === "file" && item.type.startsWith("image/"),
  );
  if (hasImage) stageImages(event);
  else otherwise(event);
}

/** A disabled composer takes no paste. */
export function pasteIntoComposer<E extends { clipboardData: DataTransfer }>(
  disabled: boolean,
  event: E,
  stageImages: (event: E) => void,
  otherwise: (event: E) => void,
) {
  if (!disabled) routeComposerPaste(event, stageImages, otherwise);
}

export function isAttachmentUnavailable(state: string): boolean {
  return state === "error" || state === "lost";
}

/** Only a ready image shows its own picture. */
export function attachmentPreviewUrl(attachment: {
  kind: string;
  state: string;
  previewUrl?: string;
}): string | null {
  return attachment.kind === "image" && attachment.state === "ready" && attachment.previewUrl
    ? attachment.previewUrl
    : null;
}
