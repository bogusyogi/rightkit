import type { DisplayJob, ErrorKind, Kind, Stage } from "../contract.js";
import { localFileType } from "./jobDisplay.js";
import { audioHostForInput, type AudioHost } from "./mediaSelection.js";

/** The host's words for the state of a job. */
export interface JobStatusLabels {
  stages: Record<Stage, string>;
  errors: Record<ErrorKind, string>;
  /** A download that keeps the video, and one that keeps only the sound. */
  downloadingVideo: string;
  downloadingAudio: string;
  /** The engine's own phase messages. */
  phases: { downloading: string; merging: string; transcribing: string; saving: string };
  /** What to call yt-dlp in the engine's messages. */
  downloader: string;
}

/** Engine text with the downloader's program name replaced. */
export function engineText(text: string, downloader: string): string {
  return text.replace(/\byt-dlp\b/gi, () => downloader);
}

function withProgress(label: string, pct: number): string {
  return pct > 0 ? `${label} ${pct}%` : label;
}

function engineMessage(message: string, labels: JobStatusLabels): string {
  const cleaned = engineText(message, labels.downloader).trim();
  if (/^download\s+\d/i.test(cleaned)) {
    return `${labels.phases.downloading} ${cleaned.slice("download ".length)}`;
  }
  const phase = cleaned.toLowerCase();
  return Object.hasOwn(labels.phases, phase) ? labels.phases[phase as keyof JobStatusLabels["phases"]] : cleaned;
}

/** The state of a job in the host's words: the outcome, else the running step with its progress. */
export function jobStatusText(job: DisplayJob, labels: JobStatusLabels): string {
  const { stage, pct } = job;
  if (stage === "error") return job.error_kind ? labels.errors[job.error_kind] : labels.stages.error;
  if (stage === "done" || stage === "cancelled") return labels.stages[stage];
  // The requested output, not the engine's terse phase message.
  if (stage === "downloading" && job.media?.video) return withProgress(labels.downloadingVideo, pct);
  if (stage === "downloading" && job.media?.audio) return withProgress(labels.downloadingAudio, pct);
  if (stage === "transcribing" || stage === "writing") return withProgress(labels.stages[stage], pct);
  if (job.msg) return engineMessage(job.msg, labels);
  return withProgress(labels.stages[stage], pct);
}

/** The host's names for sources. */
export interface SourceNames {
  kinds: Record<Kind, string>;
  audioHosts: Record<AudioHost, string>;
  localFiles: { image: string; pdf: string };
}

/** Name of a source: what a local file is, else its audio host, else its kind. */
export function sourceName(kind: Kind, input: string, names: SourceNames): string {
  const local = localFileType(kind, input);
  if (local) return names.localFiles[local];
  const audioHost = audioHostForInput(input);
  return audioHost ? names.audioHosts[audioHost] : names.kinds[kind];
}
