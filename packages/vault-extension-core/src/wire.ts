// The native host's wire: request bodies and the replies that are not secrets, built and read by the core.
import type { FillTarget, Summary } from "./frames.js";
import { core } from "./loader.js";

// A card or an identity as the popup offers it: no secret.
export interface ProfileChoice {
  id: string;
  title: string;
  label: string;
  address: string | null;
}

export function pageParams(target: FillTarget): Record<string, unknown> {
  return core.page_params(target) as Record<string, unknown>;
}

export function validItemId(value: unknown, maxChars: number): value is string {
  return core.valid_item_id(value, maxChars);
}

export function summariesOf(found: Record<string, unknown>, max: number): Summary[] {
  return core.summaries_of(found, max) as Summary[];
}

export function profileChoicesOf(found: Record<string, unknown>, max: number): ProfileChoice[] {
  return core.profile_choices_of(found, max) as ProfileChoice[];
}

export function capturedUsername(message: Record<string, unknown>): string {
  return core.captured_username(message);
}

export function captureParams(
  target: FillTarget,
  captured: { username: string; password: string },
  updateId: unknown,
): Record<string, unknown> {
  return core.capture_params(target, captured, updateId) as Record<string, unknown>;
}
