import type { DisplayJob, HistoryRow } from "../contract.js";
import { parseTimestamp } from "./format.js";
import { categoryForKind, isActiveStage, labelForSource, statusText } from "./jobDisplay.js";
import { IMAGE_KIND_LABEL } from "./mediaSelection.js";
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
}

export const DEFAULT_WORKSPACE_LABELS: WorkspaceLabels = {
  inProgress: "In Progress",
  today: "Today",
  yesterday: "Yesterday",
  previousWeek: "Previous 7 Days",
  recent: "Recent",
  audio: "Audio",
  video: "Video",
  audioTranscript: "Audio + transcript",
  videoTranscript: "Video + transcript",
  carousel: "Carousel",
  article: "Article",
  transcript: "Transcript",
};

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
  labels: WorkspaceLabels = DEFAULT_WORKSPACE_LABELS,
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
      return IMAGE_KIND_LABEL;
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
    // "Image"/"PDF" are already the right item types for local files; any
    // other local file transcribes.
    const label = labelForSource(kind, inputOf(source));
    return label === "Image" || label === "PDF" ? label : labels.transcript;
  }
  return labels.transcript;
}

export function sourceSubtitle(
  source: WorkspaceSource,
  history: HistoryRow[],
  labels: WorkspaceLabels = DEFAULT_WORKSPACE_LABELS,
): string {
  const row = historyOf(source, history);
  const duration = row?.duration_s;
  const label = labelForSource(kindOf(source), inputOf(source));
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
  labels: WorkspaceLabels = DEFAULT_WORKSPACE_LABELS,
): string {
  return source.type === "queue" && source.job.stage !== "done"
    ? statusText(source.job)
    : sourceSubtitle(source, history, labels);
}

export function sourceSections<S extends WorkspaceSource>(
  sources: S[],
  history: HistoryRow[],
  labels: WorkspaceLabels = DEFAULT_WORKSPACE_LABELS,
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

/** Short badge code of a source and its kind; the host colours it. */
export function sourceBadgeCode(source: WorkspaceSource): { badge: SourceBadgeKind; code: string } {
  const label = labelForSource(kindOf(source), inputOf(source));
  if (label === "YouTube") return { badge: "youtube", code: "YT" };
  if (label === "PDF") return { badge: "pdf", code: "PDF" };
  if (label === "Image") return { badge: "image", code: "IMG" };
  if (categoryForKind(kindOf(source)) === "web") return { badge: "web", code: "WEB" };
  if (["carousel", "reel", "instagram_post"].includes(kindOf(source)))
    return { badge: "instagram", code: "IG" };
  if (kindOf(source) === "media_url") return { badge: "audio", code: "AUD" };
  if (kindOf(source) === "local_file") {
    const ext = inputOf(source).split(".").pop()?.toUpperCase();
    return { badge: "file", code: (ext ?? "TXT").slice(0, 4) };
  }
  if (kindOf(source) === "tiktok") return { badge: "tiktok", code: "TT" };
  return { badge: "text", code: "TXT" };
}
