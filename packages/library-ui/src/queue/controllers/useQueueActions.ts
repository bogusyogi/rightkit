import { useCallback, useRef } from "react";
import type { DisplayJob, MediaSpec } from "../contract.js";
import { alreadyQueuedNotice, duplicatesOf, type AlreadyQueuedText } from "../lib/alreadyQueued.js";
import { addJobsFailure, formatInvokeError } from "../lib/errorMessage.js";
import type { JobAnnouncementLabels } from "../lib/jobAnnouncement.js";
import { insertAccepted, isTerminalStage } from "../lib/jobState.js";
import { isMac } from "../lib/platform.js";
import type { QueueClient } from "./queueClient.js";
import type { QueueStore } from "./useQueueStore.js";

/** The app's words. */
export interface QueueActionLabels extends JobAnnouncementLabels {
  /** Summary after a bulk clear that could not remove every job. */
  notRemoved: (count: number) => string;
  /** Notice for links that are already queued or running. */
  alreadyQueued: AlreadyQueuedText;
  /** Body of the system notification for a finished job; `null` when the job is no longer listed. */
  jobReady: (name: string | null) => string;
}

export interface RetryGroup {
  media: MediaSpec | null;
  jobs: DisplayJob[];
}

/** Failed jobs that can be retried blind, grouped per MediaSpec (sign-in failures are left; a transcription of a saved download retries on that download). */
export function retryGroups(jobs: readonly DisplayJob[]): RetryGroup[] {
  const failed = jobs.filter((j) => j.stage === "error" && !j.needs_auth && !j.attach_to);
  const groups = new Map<string, RetryGroup>();
  for (const j of failed) {
    const key = JSON.stringify(j.media ?? null);
    const group = groups.get(key) ?? { media: j.media ?? null, jobs: [] };
    group.jobs.push(j);
    groups.set(key, group);
  }
  return [...groups.values()];
}

/** Whether one job offers a retry: it failed or was cancelled. */
export function canRetryJob(job: Pick<DisplayJob, "stage">): boolean {
  return job.stage === "error" || job.stage === "cancelled";
}

/** Retries one job: a saved download's transcription on that download, the after-sign-in path when it waits on a sign-in, else a plain re-run. */
export function retryJob<J extends Pick<DisplayJob, "needs_auth" | "attach_to">>(
  job: J,
  actions: {
    retryAfterSignin: (job: J) => void;
    rerun: (job: J) => void;
    transcribeSaved: (targetId: string) => void;
  },
): void {
  if (job.attach_to) actions.transcribeSaved(job.attach_to);
  else if (job.needs_auth) actions.retryAfterSignin(job);
  else actions.rerun(job);
}

/** Remove, cancel, re-run, clear and retry over the queue store. */
export function useQueueActions(args: {
  client: QueueClient;
  store: QueueStore;
  notify: (message: string | null) => void;
  reportError: (message: string) => void;
  labels: QueueActionLabels;
  /** A re-run from the detail view queued a job: the host leaves the detail view. */
  onDetailRerun?: () => void;
}) {
  const { store, notify, reportError, onDetailRerun } = args;
  const { jobs, setJobs, jobsRef, earlyEventsRef, touchedRef, removedRef, insertJobs } = store;
  const clientRef = useRef(args.client);
  clientRef.current = args.client;
  const labelsRef = useRef(args.labels);
  labelsRef.current = args.labels;

  // Remove a job from the capture queue. Saved files are untouched.
  const removeJob = useCallback(
    async (id: string) => {
      const removed = jobsRef.current.find((j) => j.id === id);
      removedRef.current.add(id);
      setJobs((js) => js.filter((j) => j.id !== id));
      try {
        await clientRef.current.removeJob(id);
      } catch (e) {
        // Failed removal must restore visibility — the backend kept the job,
        // so hiding it would be a permanent phantom. Events buffered while
        // the row was hidden (e.g. it reached done) fold back in.
        removedRef.current.delete(id);
        if (removed) {
          setJobs((js) =>
            js.some((j) => j.id === id) ? js : insertAccepted(js, [removed], earlyEventsRef.current),
          );
          touchedRef.current.add(id);
        }
        reportError(formatInvokeError(e));
      }
    },
    [reportError],
  );

  // Stop an in-flight job. It stays in the list (as cancelled) so the user can
  // re-run or dismiss it deliberately. `cancelling` marks the in-flight
  // request; the terminal event acknowledgement clears it.
  const cancelJob = useCallback(
    async (id: string) => {
      setJobs((js) => js.map((j) => (j.id === id ? { ...j, cancelling: true } : j)));
      try {
        await clientRef.current.cancelJob(id);
      } catch (e) {
        setJobs((js) => js.map((j) => (j.id === id ? { ...j, cancelling: false } : j)));
        reportError(formatInvokeError(e));
      }
    },
    [reportError],
  );

  // Re-run a source by re-submitting it — the single re-run path for the whole
  // app, so there is one id scheme, one dedup pass, and the new job always
  // lands in the store.
  const rerunSource = useCallback(
    async (input: string, media?: MediaSpec) => {
      try {
        const added = await clientRef.current.addJobs([input], media ?? null);
        insertJobs(added);
        return added;
      } catch (e) {
        const failed = addJobsFailure(e);
        insertJobs(failed.accepted);
        notify(alreadyQueuedNotice(duplicatesOf(e), labelsRef.current.alreadyQueued));
        reportError(failed.message);
        return [];
      }
    },
    [insertJobs, notify, reportError],
  );

  const rerunJob = useCallback(
    (job: DisplayJob) => {
      void rerunSource(job.input, job.media ?? undefined);
    },
    [rerunSource],
  );

  const submittingRef = useRef(new Set<string>());
  /** Starts a transcription of a saved download; it replaces the failed ones. Resolves to the error text, if any. */
  const submitTranscription = useCallback(
    async (targetId: string): Promise<string | null> => {
      if (submittingRef.current.has(targetId)) return null;
      submittingRef.current.add(targetId);
      try {
        const job = await clientRef.current.transcribeSavedMedia(targetId);
        const ended = jobsRef.current.filter((j) => j.id !== job.id && j.attach_to === targetId && canRetryJob(j));
        insertJobs([job]);
        await Promise.all(ended.map((j) => removeJob(j.id)));
        return null;
      } catch (e) {
        return formatInvokeError(e);
      } finally {
        submittingRef.current.delete(targetId);
      }
    },
    [insertJobs, removeJob],
  );
  const transcribeSaved = useCallback(
    (targetId: string) => {
      void submitTranscription(targetId).then((error) => {
        if (error) reportError(error);
      });
    },
    [submitTranscription, reportError],
  );

  // Re-run from the detail view, then return to the queue so the freshly
  // queued job is visible (the detail view can't show queue state).
  const rerunFromDetail = useCallback(
    async (input: string) => {
      const added = await rerunSource(input);
      if (added.length) onDetailRerun?.();
    },
    [rerunSource, onDetailRerun],
  );

  // Bulk `remove_job` over many ids is best-effort cleanup. Failed removals
  // restore visibility — the backend kept those jobs, so the UI must too (no
  // phantom rows). One summary line surfaces the count.
  const removeMany = useCallback(
    async (removed: DisplayJob[], hide: (js: DisplayJob[]) => DisplayJob[]) => {
      if (!removed.length) return;
      for (const j of removed) removedRef.current.add(j.id);
      setJobs(hide);
      const failedIds = (
        await Promise.all(
          removed.map((j) =>
            clientRef.current
              .removeJob(j.id)
              .then(() => null)
              .catch(() => j.id),
          ),
        )
      ).filter((id): id is string => id !== null);
      if (failedIds.length) {
        const restore = removed.filter((j) => failedIds.includes(j.id));
        for (const id of failedIds) removedRef.current.delete(id);
        setJobs((js) => insertAccepted(js, restore, earlyEventsRef.current));
        for (const j of restore) touchedRef.current.add(j.id);
        reportError(labelsRef.current.notRemoved(failedIds.length));
      }
    },
    [reportError],
  );

  // Drop every finished (done) job from the queue. History/files are untouched.
  const clearCompleted = useCallback(
    () =>
      removeMany(
        jobs.filter((j) => j.stage === "done"),
        (js) => js.filter((j) => j.stage !== "done"),
      ),
    [jobs, removeMany],
  );

  // Drop every job from the queue (cancels any in-flight first via the backend).
  const clearAll = useCallback(() => removeMany(jobs, () => []), [jobs, removeMany]);

  // Re-run every errored job that can be retried blind. Replacements are
  // submitted BEFORE the old rows are dropped, so a failed submit keeps the
  // errored jobs visible; and each job's MediaSpec is preserved (grouped per
  // spec — a single call's `media` applies to every input in it).
  const retryAllFailed = useCallback(async () => {
    const groups = retryGroups(jobs);
    const targets = new Set(
      jobs.flatMap((j) => (j.stage === "error" && j.attach_to ? [j.attach_to] : [])),
    );
    for (const j of jobs) if (j.attach_to && !isTerminalStage(j.stage)) targets.delete(j.attach_to);
    if (!groups.length && !targets.size) return;
    // Each group is applied immediately after ITS acceptance: a later
    // group's rejection must not hide already-accepted replacements (or
    // re-submit them on the next retry), and a refused job keeps its old
    // row untouched.
    const failures: string[] = [];
    for (const group of groups) {
      let added: DisplayJob[];
      let replaced = group.jobs;
      try {
        added = await clientRef.current.addJobs(
          group.jobs.map((j) => j.input),
          group.media,
        );
      } catch (e) {
        const failed = addJobsFailure(e);
        notify(alreadyQueuedNotice(duplicatesOf(e), labelsRef.current.alreadyQueued));
        // A duplicates-only batch failed nothing; only a real message is an error.
        if (failed.message) failures.push(failed.message);
        // The accepted part runs already: it takes the place of its own old rows
        // only. The backend trims the links it accepts.
        added = failed.accepted;
        const inputs = new Set(added.map((j) => j.input));
        replaced = group.jobs.filter((j) => inputs.has(j.input.trim()));
      }
      if (!added.length) continue;
      const oldIds = new Set(replaced.map((j) => j.id));
      // Old rows leave only after their replacements were accepted.
      setJobs((js) =>
        insertAccepted(
          js.filter((j) => !oldIds.has(j.id)),
          added,
          earlyEventsRef.current,
        ),
      );
      for (const j of added) touchedRef.current.add(j.id);
      for (const id of oldIds) removedRef.current.add(id);
      await Promise.all(
        replaced.map((j) =>
          clientRef.current.removeJob(j.id).catch((e) => {
            // Surfaced, not swallowed (#95): the row stays visible in the
            // error toast so the user knows the backend kept it.
            failures.push(formatInvokeError(e));
          }),
        ),
      );
    }
    for (const target of targets) {
      const error = await submitTranscription(target);
      if (error) failures.push(error);
    }
    // Errors aggregate: a later group's success must not clear an earlier
    // group's failure — every refused job still has its old row.
    if (failures.length) reportError(failures.join(" · "));
  }, [jobs, notify, reportError, submitTranscription]);

  // After the user signs in and closes the sign-in browser, release any
  // lingering profile browser so the cookie store can be read, then re-run.
  const retryAfterSignin = useCallback(
    async (j: DisplayJob, options?: { skipExport?: boolean }) => {
      // macOS signs in inside the app's own window: export its cookies first.
      // A failed export keeps the job waiting instead of retrying into the same
      // auth error. Windows keeps the external browser and releases its profile.
      if (isMac && j.needs_auth && !options?.skipExport) {
        try {
          await clientRef.current.completeSignIn(j.needs_auth);
        } catch (e) {
          reportError(String(e));
          return;
        }
      } else {
        try {
          if (j.needs_auth && !options?.skipExport)
            await clientRef.current.releaseAuthBrowser(j.needs_auth);
        } catch {
          /* best-effort; advisory locks need no release on non-Windows */
        }
      }
      // Replace the waiting-on-sign-in job in place: the old row leaves
      // only after the replacement was accepted — a failed submit keeps the
      // "Needs sign-in" row visible instead of silently dropping it. The
      // backend remove is best-effort; a failure there just yields a
      // duplicate source row for one snapshot cycle.
      try {
        const added = await clientRef.current.addJobs([j.input], j.media ?? null);
        insertJobs(added);
        removedRef.current.add(j.id);
        setJobs((js) => js.filter((x) => x.id !== j.id));
        // Backend remove is still best-effort, but the failure reaches the toast.
        await clientRef.current.removeJob(j.id).catch((e) => reportError(formatInvokeError(e)));
      } catch (e) {
        reportError(formatInvokeError(e));
      }
    },
    [insertJobs, reportError],
  );

  return {
    removeJob,
    cancelJob,
    rerunSource,
    rerunJob,
    rerunFromDetail,
    clearCompleted,
    clearAll,
    retryAllFailed,
    transcribeSaved,
    retryAfterSignin,
  };
}
