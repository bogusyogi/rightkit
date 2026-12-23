// One read of each file for one run of the rules. Many rules walk the same files; on Windows every open is slow, so the bytes a rule
// read are kept until the run ends. Outside a run nothing is kept: a caller that rewrites a file between two calls reads it again.
import fs from "node:fs";
import path from "node:path";

let kept = null;

/** Run `work` with reads kept; a nested run shares the outer one. */
export function withKeptReads(work) {
  if (kept) return work();
  kept = new Map();
  try { return work(); } finally { kept = null; }
}

/** The file's bytes, or null when it cannot be read (absent, or a directory). */
export function readBytes(root, rel) {
  const file = path.join(root, rel);
  if (kept?.has(file)) return kept.get(file);
  let bytes;
  try { bytes = fs.readFileSync(file); } catch { bytes = null; }
  kept?.set(file, bytes);
  return bytes;
}
