import { useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import { compactDatabase, compactionStatus, type CompactionResult, type CompactionStatus } from "../lib/ipc/system.js";
import { useAppStore } from "../store/index.js";

// One database per webview: reserve through confirmation, execution and settlement.
type Phase = "idle" | "confirming" | "working";
let state: { phase: Phase; revision: number } = { phase: "idle", revision: 0 };
const listeners = new Set<() => void>();
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
// The revision counts finished compactions: it moves the figures on, a cancelled confirmation does not.
function setPhase(next: Phase) {
  state = { phase: next, revision: state.revision + (next === "idle" && state.phase === "working" ? 1 : 0) };
  for (const listener of listeners) listener();
}
const snapshot = () => state;
const errorText = (error: unknown) => error instanceof Error ? error.message : String(error);

/** Storage status and explicitly confirmed compaction; host owns presentation. `onError` must still
 *  show an error after the settings screen has closed, as the store's `setErr` does. */
export function useStorageSettingsModel({ active: activeOption, confirm, onError }: {
  /** Defaults to whether the Diagnostics settings tab is open. */
  active?: boolean;
  confirm: () => Promise<boolean>;
  onError: (message: string) => void;
}) {
  const onDiagnosticsTab = useAppStore((s) => s.settingsTab === "diagnostics");
  const active = activeOption ?? onDiagnosticsTab;
  const current = useSyncExternalStore(subscribe, snapshot, snapshot);
  // The last figures read; they stay while newer ones are on the way or fail to arrive.
  const [status, setStatus] = useState<CompactionStatus | null>(null);
  const [result, setResult] = useState<CompactionResult | null>(null);
  const owner = useRef<object | null>(null);
  const mounted = useRef<object | null>(null);
  useLayoutEffect(() => {
    const token = {};
    mounted.current = token;
    return () => { if (mounted.current === token) mounted.current = null; };
  }, []);
  const onErrorRef = useRef(onError);
  useLayoutEffect(() => { onErrorRef.current = onError; }, [onError]);
  useLayoutEffect(() => {
    if (!active) { owner.current = null; return; }
    const token = {};
    owner.current = token;
    return () => { if (owner.current === token) owner.current = null; };
  }, [active]);
  useEffect(() => {
    const token = owner.current;
    if (!active || !token || state.phase === "working") return;
    let cancelled = false;
    const readRevision = current.revision;
    compactionStatus().then((value) => {
      if (!cancelled && owner.current === token && state.phase !== "working" && state.revision === readRevision) setStatus(value);
    }).catch((error) => {
      if (!cancelled && owner.current === token && state.phase !== "working" && state.revision === readRevision) onErrorRef.current(errorText(error));
    });
    return () => { cancelled = true; };
  }, [active, current.revision]);

  const compact = async () => {
    const token = owner.current;
    const mount = mounted.current;
    if (!active || !token || !mount || state.phase !== "idle" || !status?.eligible) return;
    setPhase("confirming");
    try {
      if (!(await confirm()) || owner.current !== token) return;
      setPhase("working");
      setResult(null);
      try {
        const value = await compactDatabase();
        if (mounted.current === mount) setResult(value);
      } catch (error) {
        // A compaction that started always reports, also after its tab or Settings was closed.
        onErrorRef.current(errorText(error));
      }
    } catch (error) {
      if (owner.current === token) onErrorRef.current(errorText(error));
    } finally {
      setPhase("idle");
    }
  };
  const busy = current.phase === "working";
  return {
    status,
    busy,
    pending: current.phase !== "idle",
    result,
    /** The reason the database cannot be compacted now; null when it can, or none is known yet. */
    ineligibleReason: status && !status.eligible && status.reason ? status.reason : null,
    /** Compact is offered only when the database is eligible and no compaction is running. */
    canCompact: !busy && !!status?.eligible,
    compact,
  };
}
