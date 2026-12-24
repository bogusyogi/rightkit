// Retry, resume and liveness rules for generation jobs, shared by the Jobs view and the
// Generate thread. Kept free of React and the engine bridge: the engine, the consent prompt and
// the clock come in as parameters, so node tests load this file directly. Imports are type-only.

import type { GenerateRequest, JobStatus, MediaKind } from './api.js';

export const MEDIA_KINDS: readonly MediaKind[] = ['image', 'video', 'voice', 'avatar', 'music', 'sfx', 'upscale', 'lipsync'];

/** A non-terminal cloud job with no observed progress for this long is stale: its runner stopped. */
export const STALE_MS = 90_000;

/** Thrown when the engine's record of a job has no readable request; the host words it for the user. */
export const STORED_REQUEST_UNREADABLE = 'stored_request_unreadable';

/** Thrown when the engine does not record the job as failed or cancelled, so sending it again could pay twice. */
export const JOB_NOT_RETRYABLE = 'job_not_retryable';
const RETRYABLE_STATES = ['failed', 'error', 'cancelled', 'canceled'];
// What has been sent again, shared by every view. A failed job, its retry, its fallback and their
// retries are one line, named by the first job.
/** Lines with a resubmission being sent. */
const sending = new Set<string>();
/** A job sent again → the first job of its line. */
const lineOf = new Map<string, string>();
/** First job of a line → the newest job sent for it. */
const newestOf = new Map<string, string>();

/** The stored engine request, for resubmitting a job as a new one. Null when the record is unreadable. */
export function storedRequest(status: JobStatus): GenerateRequest | null {
  const raw = status as JobStatus & { request?: Partial<GenerateRequest> };
  const r = raw.request;
  if (!r || !r.provider || !r.model || typeof r.prompt !== 'string') return null;
  const kind = r.kind && MEDIA_KINDS.includes(r.kind as MediaKind) ? (r.kind as MediaKind) : undefined;
  if (!kind) return null;
  return { kind, provider: r.provider, model: r.model, prompt: r.prompt, params: r.params };
}

// ---------------------------------------------------------------------------
// Liveness: a job is alive while its visible state keeps changing.
// ---------------------------------------------------------------------------

export interface LivenessJob {
  key: string;
  /** Cloud jobs only: a local job's runner is this process. */
  source: 'cloud' | 'local';
  active: boolean;
  status: string;
  stage: string | null;
  stageMessage: string | null;
  progress: number | null;
  assets: readonly unknown[];
}

export interface Observed {
  fp: string;
  at: number;
}

export function fingerprint(j: Pick<LivenessJob, 'status' | 'stage' | 'stageMessage' | 'progress' | 'assets'>): string {
  return `${j.status}|${j.stage ?? ''}|${j.stageMessage ?? ''}|${j.progress ?? ''}|${j.assets.length}`;
}

/** Record when each job's visible state last changed, and forget jobs that are gone. */
export function observeJobs(seen: Map<string, Observed>, jobs: readonly LivenessJob[], now: number): void {
  for (const j of jobs) {
    const fp = fingerprint(j);
    const prev = seen.get(j.key);
    if (!prev || prev.fp !== fp) seen.set(j.key, { fp, at: now });
  }
  const live = new Set(jobs.map((j) => j.key));
  for (const key of [...seen.keys()]) {
    if (!live.has(key)) seen.delete(key);
  }
}

/** Keys of the cloud jobs that are active and have shown no change for `staleMs`. */
export function staleJobKeys(seen: Map<string, Observed>, jobs: readonly LivenessJob[], now: number, staleMs = STALE_MS): Set<string> {
  const stale = new Set<string>();
  for (const j of jobs) {
    if (j.source !== 'cloud' || !j.active) continue;
    const at = seen.get(j.key)?.at ?? now;
    if (now - at >= staleMs) stale.add(j.key);
  }
  return stale;
}

/** After a resume, the job counts as freshly observed, so it is not resumed again at once. */
export function markResumed(seen: Map<string, Observed>, key: string, now: number): void {
  seen.set(key, { fp: '', at: now });
}

// ---------------------------------------------------------------------------
// Upload consent. A request with local files is refused until the user agrees to upload
// those files; the same request then runs with that refusal as its approval.
// ---------------------------------------------------------------------------

export interface ConsentDeps {
  /** True when the error is the engine's refusal for local files that have not been approved. */
  isConsentRefusal(error: unknown): boolean;
  /** Asks the user. Resolves true only when they agreed to the upload the refusal names. */
  agree(refusal: unknown): Promise<boolean>;
}

/**
 * Submit once; on a consent refusal, ask, and resubmit with the refusal as approval.
 * Resolves null when the user declines (nothing is sent). Any other error propagates.
 */
export async function submitWithUploadConsent<T>(submit: (refusal?: unknown) => Promise<T>, deps: ConsentDeps): Promise<T | null> {
  try {
    return await submit();
  } catch (error) {
    if (!deps.isConsentRefusal(error)) throw error;
    if (!(await deps.agree(error))) return null;
    return await submit(error);
  }
}

// ---------------------------------------------------------------------------
// Retry: resubmit a job with the model, provider and params it was first sent with.
// ---------------------------------------------------------------------------

export interface RetryJob {
  jobId: string;
  label: string;
  aspect?: string;
}

export interface RetryDeps extends ConsentDeps {
  fetchStatus(jobId: string): Promise<JobStatus>;
  submit(request: GenerateRequest, label: string, aspect: string | undefined, refusal?: unknown): Promise<{ jobId: string }>;
  newRequestId(): string;
}

/**
 * Send a failed job's work again, as a retry or a fallback. Refused (`JOB_NOT_RETRYABLE`) until the
 * job last sent for it is recorded as failed or cancelled, so a second click cannot pay twice.
 * Resolves false when `send` sent nothing (null) or a resubmission of this job is already being sent.
 */
export async function resendJob(
  jobId: string,
  fetchStatus: RetryDeps['fetchStatus'],
  send: () => Promise<{ jobId: string } | null>
): Promise<boolean> {
  const line = lineOf.get(jobId) ?? jobId;
  if (sending.has(line)) return false;
  sending.add(line);
  try {
    const newest = newestOf.get(line);
    if (newest && !RETRYABLE_STATES.includes((await fetchStatus(newest)).status.toLowerCase())) throw new Error(JOB_NOT_RETRYABLE);
    const sent = await send();
    if (!sent) return false;
    lineOf.set(sent.jobId, line);
    newestOf.set(line, sent.jobId);
    return true;
  } finally {
    sending.delete(line);
  }
}

/**
 * Resubmit the failed job's stored request, not the model the caller has selected now.
 * The engine's status decides, not the caller's row: a held (`outcome_unknown`), running or finished
 * job is refused, as is a job already sent again (see `resendJob`). Resolves true when the new job was
 * submitted, false when the user declined the upload or a retry of this job is already being sent.
 */
export async function retryJob(job: RetryJob, deps: RetryDeps): Promise<boolean> {
  return resendJob(job.jobId, deps.fetchStatus, async () => {
    const status = await deps.fetchStatus(job.jobId);
    if (!RETRYABLE_STATES.includes(status.status.toLowerCase())) throw new Error(JOB_NOT_RETRYABLE);
    const request = storedRequest(status);
    if (!request) throw new Error(STORED_REQUEST_UNREADABLE);
    const sent: GenerateRequest = { ...request, request_id: deps.newRequestId() };
    return submitWithUploadConsent((refusal) => deps.submit(sent, job.label, job.aspect, refusal), deps);
  });
}

/**
 * Run a local job again on this computer: the cloud engine has no record of it. The size is read from
 * the job's `<width>x<height>` aspect. Resolves false when its model is no longer listed.
 */
export async function retryLocalJob<P extends { id: string; defaults: { width: number; height: number } }>(
  job: { model: string; prompt: string; aspect?: string },
  profiles: readonly P[],
  submit: (profile: P, prompt: string, width: number, height: number) => Promise<unknown>
): Promise<boolean> {
  const profile = profiles.find((p) => p.id === job.model);
  if (!profile) return false;
  const size = /^(\d+)x(\d+)$/.exec(job.aspect ?? '');
  await submit(profile, job.prompt, size ? Number(size[1]) : profile.defaults.width, size ? Number(size[2]) : profile.defaults.height);
  return true;
}

// ---------------------------------------------------------------------------
// Resume: the engine's job.run makes this process the job's runner.
// ---------------------------------------------------------------------------

export interface ResumeDeps {
  run(jobId: string): Promise<unknown>;
  markResumed(): void;
  refresh(): Promise<unknown>;
}

export async function resumeJob(jobId: string, deps: ResumeDeps): Promise<void> {
  await deps.run(jobId);
  deps.markResumed();
  await deps.refresh();
}
