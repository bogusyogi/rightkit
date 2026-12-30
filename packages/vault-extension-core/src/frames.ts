// WHERE a fill may go and whether the place is still the same, decided by the core from the browser's own report of a frame.
import { core } from "./loader.js";

export interface FrameSnapshot {
  tabId: number;
  frameId: number;
  parentFrameId: number;
  documentId: string | null;
  documentLifecycle: string | null;
  url: string;
  errorOccurred: boolean;
}

export type OriginProposal = { ok: true; origin: string } | { ok: false; reason: string };

export function proposeOrigin(url: string): OriginProposal {
  return core.propose_origin(url) as OriginProposal;
}

export interface FillTarget {
  tabId: number;
  frameId: number;
  documentId: string;
  origin: string;
  topOrigin: string;
  topDocumentId: string;
}

export type TargetVerdict = { ok: true; target: FillTarget } | { ok: false; reason: string };

export function checkFillFrame(top: FrameSnapshot, target: FrameSnapshot, ancestors: FrameSnapshot[]): TargetVerdict {
  return core.check_fill_frame(top, target, ancestors) as TargetVerdict;
}

export function frameChanged(before: FillTarget, after: FillTarget): string | null {
  return core.frame_changed(before, after) ?? null;
}

export function tabAgreesWithTop(tab: { url?: string; status?: string }, top: FrameSnapshot): boolean {
  return core.tab_agrees_with_top(tab, top);
}

export interface Summary {
  id: string;
  title: string;
  username: string;
}

export function proposeUpdate(username: string, offered: Summary[]): { id: string; title: string } | null {
  return core.propose_update(username, offered) as { id: string; title: string } | null;
}

export const MAX_PASSWORD_BYTES = 1024;
export const MAX_USERNAME_CHARS = 256;

export function validCaptureFields(username: unknown, password: unknown): boolean {
  return core.valid_capture_fields(username, password);
}
