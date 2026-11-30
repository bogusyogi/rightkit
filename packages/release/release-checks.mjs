export class ReleaseCheckError extends Error {
  constructor(message) { super(message); this.name = "ReleaseCheckError"; this.code = "RK_RELEASE_CHECK"; }
}

const SCRIPT = /^[^\s\0]+$/;
const ENTRY_KEYS = new Set(["script", "expectOutput", "forbidOutput"]);

const stringList = (value, label) => {
  if (value === undefined) return [];
  const list = Array.isArray(value) ? value : [value];
  if (!list.length || list.some((item) => typeof item !== "string" || item === "")) throw new ReleaseCheckError(`${label} must be a non-empty string or a list of non-empty strings`);
  return list;
};

export function releaseCheckEntry(entry, index = 0) {
  const label = `checks[${index}]`;
  if (typeof entry === "string" || entry === false) return { script: entry, expect: [], forbid: [] };
  if (entry === null || typeof entry !== "object" || Array.isArray(entry)) throw new ReleaseCheckError(`${label} must be a script name or { script, expectOutput?, forbidOutput? }`);
  const unknown = Object.keys(entry).filter((key) => !ENTRY_KEYS.has(key));
  if (unknown.length) throw new ReleaseCheckError(`${label} has unknown key(s): ${unknown.join(", ")} (allowed: ${[...ENTRY_KEYS].join(", ")})`);
  if (typeof entry.script !== "string" || !SCRIPT.test(entry.script)) throw new ReleaseCheckError(`${label}.script must be a package script name`);
  const expect = stringList(entry.expectOutput, `${label}.expectOutput`);
  const forbid = stringList(entry.forbidOutput, `${label}.forbidOutput`);
  if (!expect.length && !forbid.length) throw new ReleaseCheckError(`${label} names no expectOutput or forbidOutput; use the script name alone for an exit-status check`);
  return { script: entry.script, expect, forbid };
}

export function releaseCheckOutputProblems({ script, expect, forbid }, output) {
  if (output === null || output === undefined) return [];
  const text = String(output);
  return [
    ...expect.filter((needle) => !text.includes(needle)).map((needle) => `check ${JSON.stringify(script)} output does not contain ${JSON.stringify(needle)}`),
    ...forbid.filter((needle) => text.includes(needle)).map((needle) => `check ${JSON.stringify(script)} output contains the forbidden ${JSON.stringify(needle)}`),
  ];
}

export async function runConfiguredChecks({ packageManager, checks = [], workdir, skipChecks = false, run }) {
  if (skipChecks) return;
  const entries = checks.map((entry, index) => releaseCheckEntry(entry, index));
  for (const entry of entries) {
    if (!entry.expect.length && !entry.forbid.length) { await run(packageManager, entry.script, workdir); continue; }
    const output = await run(packageManager, entry.script, workdir, { captureStdout: true });
    const problems = releaseCheckOutputProblems(entry, output);
    if (problems.length) throw new ReleaseCheckError(problems.join("; "));
  }
}
