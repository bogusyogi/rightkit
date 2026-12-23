import { useCallback, useEffect, useRef, useState } from "react";
import type { DisplayJob, JobEvent } from "../contract.js";
import {
  announceJobChanges,
  type JobAnnouncementLabels,
  type SeenStages,
} from "../lib/jobAnnouncement.js";
import { insertAccepted, reconcileSnapshot } from "../lib/jobState.js";

/** The queue rows, the snapshot-merge barrier and the finished-job announcement. */
export function useQueueStore(labels: JobAnnouncementLabels) {
  const labelsRef = useRef(labels);
  labelsRef.current = labels;
  const [jobs, setJobs] = useState<DisplayJob[]>([]);
  const jobsRef = useRef<DisplayJob[]>([]);
  // Polite screen-reader announcement of finished or failed jobs (#100).
  const announcedStages = useRef<SeenStages>(new Map());
  const [announcement, setAnnouncement] = useState("");
  // Events for jobs whose add response hasn't landed yet, plus the
  // snapshot-merge barrier: ids mutated (touched) or deleted (removed)
  // since the current get_jobs request started. Both reset per request —
  // accumulating across requests lets stale snapshots resurrect rows the
  // backend already dropped.
  const earlyEventsRef = useRef<Map<string, JobEvent>>(new Map());
  const touchedRef = useRef<Set<string>>(new Set());
  const removedRef = useRef<Set<string>>(new Set());
  const snapshotSeqRef = useRef(0);

  // Insert backend-accepted jobs ahead of current rows — dedupes ids that
  // events/snapshots already surfaced and folds in buffered early events.
  const insertJobs = useCallback((added: DisplayJob[]) => {
    setJobs((js) => {
      const next = insertAccepted(js, added, earlyEventsRef.current);
      for (const j of added) touchedRef.current.add(j.id);
      return next;
    });
  }, []);

  useEffect(() => {
    jobsRef.current = jobs;
  }, [jobs]);

  useEffect(() => {
    const { message, next } = announceJobChanges(
      announcedStages.current,
      jobs,
      labelsRef.current,
    );
    announcedStages.current = next;
    if (message) setAnnouncement(message);
  }, [jobs]);

  // The awaited snapshot is a base, not "newest": rows touched by events or
  // inserts since the request started keep their live values, and a stale
  // (superseded) response is dropped rather than merged.
  // A new request supersedes any in-flight one: the seq guard drops
  // superseded responses, and the barrier resets to this request start
  // so only mutations during THIS flight shield live rows.
  const beginSnapshot = useCallback(() => {
    const seq = ++snapshotSeqRef.current;
    touchedRef.current.clear();
    removedRef.current.clear();
    return seq;
  }, []);
  const applySnapshot = useCallback((seq: number, persisted: DisplayJob[]) => {
    if (seq !== snapshotSeqRef.current) return;
    setJobs((live) =>
      reconcileSnapshot(
        live,
        persisted,
        touchedRef.current,
        removedRef.current,
        earlyEventsRef.current,
      ),
    );
  }, []);

  return {
    jobs,
    setJobs,
    jobsRef,
    announcement,
    earlyEventsRef,
    touchedRef,
    removedRef,
    insertJobs,
    beginSnapshot,
    applySnapshot,
  };
}

export type QueueStore = ReturnType<typeof useQueueStore>;
