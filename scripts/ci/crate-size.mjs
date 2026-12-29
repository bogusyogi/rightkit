// One crate's src/ stays at or under 20,000 Rust lines. A crate that was larger when the rule arrived has its own ceiling in
// ci/crate-line-ceilings.json, which only moves down: growth fails, and so does a ceiling left far above what the crate holds now.
import fs from "node:fs";
import path from "node:path";

export const MAX_LINES = 20_000;
/** How far a crate may shrink before its ceiling has to follow, so that a small deletion needs no second edit. */
export const SLACK = 500;
export const CEILINGS = "ci/crate-line-ceilings.json";

export function crateLines({ root, files }) {
  const lines = new Map();
  for (const file of files) {
    const crate = /^crates\/([^/]+)\/src\/.+\.rs$/.exec(file)?.[1];
    if (!crate) continue;
    const text = fs.readFileSync(path.join(root, file), "utf8");
    lines.set(crate, (lines.get(crate) ?? 0) + text.split("\n").length - (text.endsWith("\n") ? 1 : 0));
  }
  return lines;
}

export function crateSizeProblems({ root, files }) {
  if (!files.includes("scripts/preflight.mjs")) return []; // not RightKit's tree
  const lines = crateLines({ root, files });
  const ceilings = files.includes(CEILINGS) ? JSON.parse(fs.readFileSync(path.join(root, CEILINGS), "utf8")) : {};
  const problems = [];
  for (const [crate, count] of [...lines].sort()) {
    const file = `crates/${crate}/Cargo.toml`;
    const ceiling = ceilings[crate];
    if (ceiling === undefined) {
      if (count > MAX_LINES) problems.push({ file, problem: `crates/${crate}/src has ${count} Rust lines, over ${MAX_LINES}`, fix: "move a part into a crate of its own; no new ceiling is added for a crate that grew past the limit" });
    } else if (count <= MAX_LINES) {
      problems.push({ file, problem: `crates/${crate}/src is down to ${count} Rust lines and needs no ceiling any more`, fix: `delete "${crate}" from ${CEILINGS}` });
    } else if (count > ceiling) {
      problems.push({ file, problem: `crates/${crate}/src grew to ${count} Rust lines, over its ceiling of ${ceiling}`, fix: "delete or move out at least as many lines as the change adds; never raise the ceiling" });
    } else if (ceiling - count > SLACK) {
      problems.push({ file, problem: `crates/${crate}/src is down to ${count} Rust lines, but its ceiling is still ${ceiling}`, fix: `set "${crate}" to ${count} in ${CEILINGS}` });
    }
  }
  for (const crate of Object.keys(ceilings)) {
    if (!lines.has(crate)) problems.push({ problem: `${CEILINGS} names ${crate}, which has no Rust source`, fix: `delete "${crate}" from ${CEILINGS}` });
  }
  return problems;
}
