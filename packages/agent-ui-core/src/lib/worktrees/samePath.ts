import { displayPath, foldWindowsPathCase } from "../utils.js";

/**
 * A worktree path reduced for comparison: display form, no trailing separator, and one
 * case for Windows paths. Other paths keep their case, which can tell two folders apart.
 */
export function samePath(path: string): string {
  return foldWindowsPathCase(displayPath(path)).replace(/[\\/]+$/, "");
}
