import { type AuthStatus, type DoctorReport, isSignedIn, type WhisperRuntimeStatus } from "../contract.js";

/** Which state a source's account row shows; the host words it. */
export function accountState(status: AuthStatus | undefined): "checking" | "signed-in" | "signed-out" {
  if (!status) return "checking";
  return isSignedIn(status) ? "signed-in" : "signed-out";
}

/** Which state the speech service row shows; a refresh keeps the last report on screen. */
export function speechRuntimeState(
  status: WhisperRuntimeStatus | null,
  loading: boolean,
): "checking" | "running" | "stopped" | "unreported" {
  if (!status) return loading ? "checking" : "unreported";
  return status.tdt_model_ok ? "running" : "stopped";
}

const DOCTOR_PASSES = {
  directml: (report: DoctorReport) => report.directml,
  model: (report: DoctorReport) => report.model_ok,
  ort: (report: DoctorReport) => report.ort_dylib_ok,
  ytdlp: (report: DoctorReport) => report.ytdlp,
  ffmpeg: (report: DoctorReport) => report.ffmpeg,
  ocr: (report: DoctorReport) => report.ocr_available ?? false,
  cookies: (report: DoctorReport) => report.cookies_present,
};

/** The engine's doctor report as pass/fail checks, listed in the order of the host's names. */
export function ingestDoctorChecks(
  names: Record<keyof typeof DOCTOR_PASSES, string>,
): [id: string, label: string, pass: (report: DoctorReport) => boolean][] {
  return (Object.keys(names) as (keyof typeof DOCTOR_PASSES)[]).map((id) => [id, names[id], DOCTOR_PASSES[id]]);
}
