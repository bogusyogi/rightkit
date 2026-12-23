import { displayPath } from "../utils.js";

/** A worktree path reduced for comparison: display form, no trailing separator, case-folded. */
export function samePath(path: string): string {
  return displayPath(path).replace(/[\\/]+$/, "").toLowerCase();
}
