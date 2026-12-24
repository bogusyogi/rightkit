/** One engine readiness check as a host shows it. The host words the states. */
import type { DoctorReport } from "./engine.js";

export type ReadinessState = "ok" | "waiting" | "unavailable" | "attention";

/**
 * `waiting` until the check is reported, except that an `optional` check absent from a loaded report
 * is `unavailable`, as is an optional check that is not ok: it never reads as needing attention.
 * `reported` is the engine's lower-cased status, or `missing` when it reported no such check.
 */
export function readinessCheck(doctor: DoctorReport | null | undefined, id: string, optional = false) {
  const check = doctor?.readiness?.checks?.find((c) => c.id === id);
  const reported = check ? (check.status ?? "").toLowerCase() : "missing";
  const waiting = !check && !(optional && doctor);
  const state: ReadinessState =
    check && reported === "ok" ? "ok" : waiting ? "waiting" : optional ? "unavailable" : "attention";
  return { state, reported, detail: check?.detail };
}
