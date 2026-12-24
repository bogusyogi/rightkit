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
/** Jobs with a retry in flight, shared by every view. */
const retrying = new Set<string>();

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
  submit(request: GenerateRequest, label: string, aspect: string | undefined, refusal?: unknown): Promise<unknown>;
  newRequestId(): string;
}

/**
 * Resubmit the failed job's stored request, not the model the caller has selected now.
 * The engine's status decides, not the caller's row: a held (`outcome_unknown`), running or finished
 * job is refused. Resolves true when the new job was submitted, false when the user declined the
 * upload or a retry of this job is already being sent.
 */
export async function retryJob(job: RetryJob, deps: RetryDeps): Promise<boolean> {
  if (retrying.has(job.jobId)) return false;
  retrying.add(job.jobId);
  try {
    const status = await deps.fetchStatus(job.jobId);
    if (!RETRYABLE_STATES.includes(status.status.toLowerCase())) throw new Error(JOB_NOT_RETRYABLE);
    const request = storedRequest(status);
    if (!request) throw new Error(STORED_REQUEST_UNREADABLE);
    const sent: GenerateRequest = { ...request, request_id: deps.newRequestId() };
    const done = await submitWithUploadConsent((refusal) => deps.submit(sent, job.label, job.aspect, refusal), deps);
    return done !== null;
  } finally {
    retrying.delete(job.jobId);
  }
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
