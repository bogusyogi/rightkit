// Upload consent: the engine's refusal for local files that have not been approved, read as data.
// The host words the prompt and asks the user.
import { errorCode, errorDetails } from './api.js';

/** Engine error code for a local reference image that has not been approved for upload. */
export const FAL_UPLOAD_CONFIRM_CODE = 'upload_confirmation_required';

export function needsFalUploadConfirmation(error: unknown): boolean {
  return errorCode(error) === FAL_UPLOAD_CONFIRM_CODE;
}

const fileNameOf = (path: string): string => path.split(/[\\/]/).filter(Boolean).pop() || 'image';

/**
 * File names for the upload prompt: the engine's `details.paths` when it sent them, else the caller's
 * `fallback` (names the caller already knows from the request). Names are never parsed from the message.
 */
export function falUploadNames(error: unknown, fallback: string[] = []): string[] {
  const paths = errorDetails(error)?.paths;
  const names = Array.isArray(paths)
    ? paths.filter((p): p is string => typeof p === 'string' && p.trim() !== '').map(fileNameOf)
    : [];
  return names.length ? names : fallback;
}

/** Local image count from the engine's `details.count`, or null when absent. */
export function falUploadCount(error: unknown): number | null {
  const count = errorDetails(error)?.count;
  return typeof count === 'number' && Number.isInteger(count) && count > 0 ? count : null;
}

