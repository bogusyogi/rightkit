import type { DisplayJob, HistoryRow, Kind } from "../contract.js";
import { parseTimestamp } from "./format.js";
import { categoryForKind, isActiveStage, localFileType } from "./jobDisplay.js";
import type { ListMove } from "@rightkit/platform-ui/headless";

/** One row of a workspace list: a queue job or a saved history row. */
export type WorkspaceSource =
  | { type: "queue"; id: string; job: DisplayJob; title: string; searchText: string }
  | { type: "saved"; id: string; row: HistoryRow; title: string; searchText: string };

export type WorkspaceStatusFilter = "all" | "active" | "attention" | "saved";
export type WorkspaceSourceFilter =
  | WorkspaceStatusFilter
  | "video"
  | "social"
  | "document"
  | "web"
  | "audio";

export const LIST_KEY_MOVES: Record<string, ListMove | undefined> = {
  ArrowDown: "next",
  ArrowUp: "prev",
  Home: "first",
  End: "last",
};

export const inputOf = (source: WorkspaceSource) =>
  source.type === "queue" ? source.job.input : source.row.url;
export const kindOf = (source: WorkspaceSource) =>
  source.type === "queue" ? source.job.kind : source.row.kind;
export const activeOf = (source: WorkspaceSource) =>
  source.type === "queue" && isActiveStage(source.job.stage, { includeQueued: true });

export const failedOf = (source: WorkspaceSource) =>
  source.type === "queue" && source.job.stage === "error";

/** The letters of a plain file's badge: its extension, four at most. */
export const fileBadgeCode = (extension: string | undefined) =>
  (extension ?? "TXT").toUpperCase().slice(0, 4);

export function isStatusFilter(filter: WorkspaceSourceFilter): filter is WorkspaceStatusFilter {
  return ["all", "active", "attention", "saved"].includes(filter);
}

/** The type filters (video, social, document, web, audio); status filters match everything. */
export function matchesSourceFilter(
  source: WorkspaceSource,
  filter: WorkspaceSourceFilter,
): boolean {
  if (isStatusFilter(filter)) return true;
  if (filter === "audio")
    return (
      /\.(mp3|m4a|wav|ogg|flac)(?:$|\?)/i.test(inputOf(source)) || kindOf(source) === "media_url"
    );
  const kind = kindOf(source);
  if (filter === "social")
    return ["reel", "carousel", "instagram_post", "threads", "facebook"].includes(kind);
  const category = categoryForKind(kind);
  return filter === "video"
    ? ["youtube", "tiktok", "video_url"].includes(kind) ||
        /\.(mp4|mov|mkv|webm|avi)$/i.test(inputOf(source))
    : filter === "document"
      ? category === "document"
      : category === filter;
}

/** The app's words for the list groups, item types, sources and job states. */
export interface WorkspaceLabels {
  inProgress: string;
  today: string;
  yesterday: string;
  previousWeek: string;
  recent: string;
  audio: string;
  video: string;
  audioTranscript: string;
  videoTranscript: string;
  carousel: string;
  article: string;
  transcript: string;
  /** Saved image files of a post. */
  images: string;
  /** A local image file. */
  image: string;
  /** A local PDF file. */
  pdf: string;
  /** Name of a source: its platform, or what a local file is (`image` and `pdf` above). */
  source: (kind: Kind, input: string) => string;
  /** State of a job that is not done. */
  status: (job: DisplayJob) => string;
}

function parseDate(raw: string | undefined): Date | null {
  return raw ? parseTimestamp(raw) : null;
}

export function historyOf(source: WorkspaceSource, history: HistoryRow[]) {
  return source.type === "saved" ? source.row : history.find((row) => row.id === source.id);
}

export function rowDate(source: WorkspaceSource, history: HistoryRow[]): string {
  if (activeOf(source)) return "";
  const date = parseDate(historyOf(source, history)?.created_at);
  if (!date) return "";
  return date.toLocaleDateString() === new Date().toLocaleDateString()
    ? date.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })
    : date.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

/** Item-type label for a list row (WS-4): what the job produced — media
 * actions first (Audio / Video / + transcript), then the non-media kinds. A
 * queue row reads its `media` spec; a saved row reads `media_action` on the
 * history record. */
export function typeLabelForSource(
  source: WorkspaceSource,
  history: HistoryRow[],
  labels: WorkspaceLabels,
): string {
  const spec = source.type === "queue" ? source.job.media : undefined;
  const action =
    spec?.action === "images"
      ? "download_images"
      : spec && spec.action !== "transcribe"
        ? `${spec.action === "both" ? "both" : "download"}_${spec.video ? "video" : "audio"}`
        : (historyOf(source, history)?.media_action ?? "transcribe");
  switch (action) {
    case "download_images":
      return labels.images;
    case "download_audio":
      return labels.audio;
    case "download_video":
      return labels.video;
    case "both_audio":
      return labels.audioTranscript;
    case "both_video":
      return labels.videoTranscript;
  }
  const kind = kindOf(source);
  if (kind === "carousel") return labels.carousel;
  if (kind === "article") return labels.article;
  if (kind === "local_file") {
    // A local image or PDF is its own item type; any other local file transcribes.
    const type = localFileType(kind, inputOf(source));
    return type ? labels[type] : labels.transcript;
  }
  return labels.transcript;
}

export function sourceSubtitle(
  source: WorkspaceSource,
  history: HistoryRow[],
  labels: WorkspaceLabels,
): string {
  const row = historyOf(source, history);
  const duration = row?.duration_s;
  const label = labels.source(kindOf(source), inputOf(source));
  const type = typeLabelForSource(source, history, labels);
  // "YouTube · Video · 67:22" — but a local image stays "Image · 0:12", not
  // "Image · Image".
  const head = type === label ? label : `${label} · ${type}`;
  return duration
    ? `${head} · ${Math.floor(duration / 60)}:${String(Math.floor(duration % 60)).padStart(2, "0")}`
    : head;
}

/** The second line of a list row: the job's status until it is done, else the subtitle. */
export function sourceRowLine(
  source: WorkspaceSource,
  history: HistoryRow[],
  labels: WorkspaceLabels,
): string {
  return source.type === "queue" && source.job.stage !== "done"
    ? labels.status(source.job)
    : sourceSubtitle(source, history, labels);
}

export function sourceSections<S extends WorkspaceSource>(
  sources: S[],
  history: HistoryRow[],
  labels: WorkspaceLabels,
): [string, S[]][] {
  const groups = new Map<string, S[]>();
  const active = sources.filter((source) => source.type === "queue" && source.job.stage !== "done");
  const priority = (source: WorkspaceSource) =>
    source.type !== "queue"
      ? 4
      : source.job.needs_auth
        ? 0
        : ["error", "cancelled"].includes(source.job.stage)
          ? 1
          : source.job.stage === "queued"
            ? 3
            : 2;
  active.sort((left, right) => priority(left) - priority(right));
  if (active.length) groups.set(labels.inProgress, active);
  const done = sources
    .filter((source) => source.type !== "queue" || source.job.stage === "done")
    .sort(
      (a, b) =>
        (parseDate(historyOf(b, history)?.created_at)?.getTime() ?? 0) -
        (parseDate(historyOf(a, history)?.created_at)?.getTime() ?? 0),
    );
  const today = new Date();
  today.setHours(0, 0, 0, 0);
  const yesterday = new Date(today);
  yesterday.setDate(yesterday.getDate() - 1);
  const week = new Date(today);
  week.setDate(week.getDate() - 7);
  for (const source of done) {
    const date = parseDate(historyOf(source, history)?.created_at);
    const group = !date
      ? labels.recent
      : date >= today
        ? labels.today
        : date >= yesterday
          ? labels.yesterday
          : date >= week
            ? labels.previousWeek
            : date.toLocaleDateString(undefined, {
                month: "long",
                ...(date.getFullYear() !== today.getFullYear() ? { year: "numeric" as const } : {}),
              });
    groups.set(group, [...(groups.get(group) ?? []), source]);
  }
  return [...groups];
}

export type SourceBadgeKind =
  | "youtube"
  | "pdf"
  | "image"
  | "web"
  | "instagram"
  | "audio"
  | "file"
  | "tiktok"
  | "text";

/** Badge kind of a source, with the extension of a local file; the host words and colours it. */
export function sourceBadge(source: WorkspaceSource): {
  badge: SourceBadgeKind;
  extension?: string;
} {
  const kind = kindOf(source);
  if (kind === "youtube") return { badge: "youtube" };
  const local = localFileType(kind, inputOf(source));
  if (local) return { badge: local };
  if (categoryForKind(kind) === "web") return { badge: "web" };
  if (["carousel", "reel", "instagram_post"].includes(kind)) return { badge: "instagram" };
  if (kind === "media_url") return { badge: "audio" };
  if (kind === "local_file") return { badge: "file", extension: inputOf(source).split(".").pop() };
  if (kind === "tiktok") return { badge: "tiktok" };
  return { badge: "text" };
}
