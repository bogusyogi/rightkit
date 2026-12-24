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
// What has been sent again, shared by every view. A job, its retry, its fallback, a Run repeating it
// and their retries are one line, named by the first job.
/** Lines with a resubmission being sent. */
const sending = new Set<string>();
/** A job sent again → the first job of its line. */
const lineOf = new Map<string, string>();
/** First job of a line → the newest job sent for it. */
const newestOf = new Map<string, string>();
/** Request → the id it was first sent under, kept until the engine answers. */
const unanswered = new Map<string, string>();
const isDead = (status: string) => RETRYABLE_STATES.includes(status.toLowerCase());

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

/** What a submit answers. `deduplicated`: the engine already had a job under the request id and sent nothing. */
export interface SentJob {
  jobId: string;
  status?: string;
  deduplicated?: boolean;
  /** What was asked for, to check a `deduplicated` answer against the job's stored request. */
  kind?: string;
  provider?: string;
  model?: string;
  prompt?: string;
}

export interface RetryDeps extends ConsentDeps {
  fetchStatus(jobId: string): Promise<JobStatus>;
  submit(request: GenerateRequest, label: string, aspect: string | undefined, refusal?: unknown): Promise<SentJob>;
}

/**
 * Send a job's work again: a retry, a fallback, or a Run that repeats it (`jobIds`, newest last).
 * Refused (`JOB_NOT_RETRYABLE`) unless `mayFollow` accepts the engine's status of the newest job sent
 * for each, by default failed or cancelled, so a second click cannot pay twice.
 *
 * `send` gets a request id made from that newest job. The engine answers a known id with the job it
 * already has, whatever the request says, so a lost answer or a restart does not send twice; when
 * that job has since failed or been cancelled, the next id is made from it. A live or finished job
 * handed back for another kind, provider, model or prompt is refused (`JOB_NOT_RETRYABLE`).
 * Resolves null when `send` sent nothing (null) or a resubmission of the line is already being sent.
 */
export async function resendJob<T extends SentJob>(
  jobIds: string | readonly string[],
  fetchStatus: RetryDeps['fetchStatus'],
  send: (requestId: string) => Promise<T | null>,
  mayFollow: (status: string) => boolean = isDead
): Promise<T | null> {
  const ids = typeof jobIds === 'string' ? [jobIds] : jobIds;
  const lines = [...new Set(ids.map((id) => lineOf.get(id) ?? id))];
  if (lines.some((line) => sending.has(line))) return null;
  lines.forEach((line) => sending.add(line));
  try {
    let newest = '';
    for (const line of lines) {
      newest = newestOf.get(line) ?? line;
      if (!mayFollow((await fetchStatus(newest)).status)) throw new Error(JOB_NOT_RETRYABLE);
    }
    const followed = new Set<string>();
    for (;;) {
      const sent = await send(`resend-${newest}`);
      if (!sent) return null;
      newest = sent.jobId;
      for (const line of lines) newestOf.set(line, newest);
      lineOf.set(newest, lines[lines.length - 1]);
      if (!sent.deduplicated || followed.has(newest)) return sent;
      if (!isDead(sent.status ?? '')) {
        const held = storedRequest(await fetchStatus(newest));
        if (!held || (['kind', 'provider', 'model', 'prompt'] as const).some((k) => held[k] !== sent[k])) throw new Error(JOB_NOT_RETRYABLE);
        return sent;
      }
      followed.add(newest);
    }
  } finally {
    lines.forEach((line) => sending.delete(line));
  }
}

/**
 * Send a request that follows no earlier job. Until the engine answers, the same request is sent
 * under the same id, so sending it again after a lost answer finds the job instead of paying again.
 */
export async function sendOnce<T extends SentJob>(request: GenerateRequest, newRequestId: () => string, send: (request: GenerateRequest) => Promise<T | null>): Promise<T | null> {
  const key = JSON.stringify([request.kind, request.provider, request.model, request.prompt, request.params]);
  const sendUnder = (requestId: string) => {
    unanswered.set(key, requestId);
    return send({ ...request, request_id: requestId });
  };
  let answer = await sendUnder(unanswered.get(key) ?? newRequestId());
  // The job of a lost answer has since failed or been cancelled: this send is a new one.
  if (answer?.deduplicated && isDead(answer.status ?? '')) answer = await sendUnder(newRequestId());
  // Null: the upload was declined and nothing was sent. The id stays, an earlier send may hold it.
  if (answer !== null) unanswered.delete(key);
  return answer;
}

/**
 * Resubmit the failed job's stored request, not the model the caller has selected now.
 * The engine's status decides, not the caller's row: a held (`outcome_unknown`), running or finished
 * job is refused, as is a job already sent again (see `resendJob`). Resolves true when a job was
 * submitted or found, false when the user declined the upload or a retry of this job is already being sent.
 */
export async function retryJob(job: RetryJob, deps: RetryDeps): Promise<boolean> {
  const sent = await resendJob(job.jobId, deps.fetchStatus, async (requestId) => {
    const status = await deps.fetchStatus(job.jobId);
    if (!isDead(status.status)) throw new Error(JOB_NOT_RETRYABLE);
    const request = storedRequest(status);
    if (!request) throw new Error(STORED_REQUEST_UNREADABLE);
    const again: GenerateRequest = { ...request, request_id: requestId };
    return submitWithUploadConsent((refusal) => deps.submit(again, job.label, job.aspect, refusal), deps);
  });
  return sent !== null;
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
