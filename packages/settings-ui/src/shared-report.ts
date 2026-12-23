// One doctor report call serves every check that runs while it is in flight; its notes are an external store.
import type { DoctorCheck } from "./hooks.js";

export interface SharedReport<R> {
  report(): Promise<R>;
  /** Latest report notes; stable until the next report (for `useSyncExternalStore`). */
  notes(): string[];
  subscribe(listener: () => void): () => void;
  /** One check per table entry, each reading the shared report. */
  checks(
    table: ReadonlyArray<readonly [id: string, label: string, pick: (report: R) => boolean]>,
    failDetail?: string,
  ): DoctorCheck[];
}

export function createSharedReport<R>(
  fetchReport: () => Promise<R>,
  notesOf: (report: R) => string[],
): SharedReport<R> {
  let inflight: Promise<R> | null = null;
  let lastNotes: string[] = [];
  const listeners = new Set<() => void>();
  function report(): Promise<R> {
    if (!inflight) {
      const p = fetchReport().then((value) => {
        lastNotes = notesOf(value);
        for (const listener of listeners) listener();
        return value;
      });
      inflight = p;
      const clear = () => {
        if (inflight === p) inflight = null;
      };
      p.then(clear, clear);
    }
    return inflight;
  }
  return {
    report,
    notes: () => lastNotes,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    checks: (table, failDetail = "Not found") =>
      table.map(([id, label, pick]) => ({
        id,
        label,
        run: async () => (pick(await report()) ? { ok: true } : { ok: false, detail: failDetail }),
      })),
  };
}
