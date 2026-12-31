// G47: the check of every past failure in regressions.json that reads files only runs on every commit.
// A check that needs a build is the Gate's own test and is not run here.
import { spawnSync } from "node:child_process";
import path from "node:path";

const RUNNER = "scripts/regression/check-case.mjs";

/** Failures known to be back, each with who fixes it. An entry whose check passes again must be removed. */
export const KNOWN_OPEN = Object.freeze({});

const runCase = (root, id) => {
  const run = spawnSync(process.execPath, [path.join(root, RUNNER), id], { cwd: root, encoding: "utf8", timeout: 120_000 });
  if (run.error?.code === "ETIMEDOUT") return { ok: false, late: true };
  return { ok: run.status === 0 && run.stdout.includes(`PASS ${id}`), text: (run.stderr || run.error?.message || run.stdout || "").trim() };
};

export function regressionProblems({ root, register, known = KNOWN_OPEN, run = (id) => runCase(root, id) }) {
  const ids = (register?.cases ?? []).filter((c) => c.check?.command?.[1] === RUNNER).map((c) => c.id);
  const problems = Object.keys(known).filter((id) => !ids.includes(id)).map((id) => ({
    file: "scripts/ci/regressions-hold.mjs", subject: id, problem: `${id} is listed as open but has no check in regressions.json`, fix: "remove it from KNOWN_OPEN",
  }));
  for (const id of ids) {
    const { ok, text, late } = run(id);
    if (late) { problems.push({ file: "regressions.json", subject: id, problem: `${id} gave no answer in 120 s, so it was not checked`, fix: "run preflight again when the machine is less busy" }); continue; }
    if (ok && known[id]) problems.push({ file: "scripts/ci/regressions-hold.mjs", subject: id, problem: `${id} holds again`, fix: "remove it from KNOWN_OPEN" });
    if (!ok && !known[id]) problems.push({ file: "regressions.json", subject: id, problem: `a past failure is back: ${text}`, fix: "restore the fix, or point the check at the code that does this job now" });
  }
  return problems;
}
