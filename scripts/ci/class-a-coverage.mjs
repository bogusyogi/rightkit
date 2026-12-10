// G36: every check that runs after Class A is mapped to the Class A scans or rules that find its failures first, and names what
// only it can find (ci/class-a-coverage.json). The R2.2 step 4 proof failed after a 3 h 47 min cold build on a fault no Class A
// rule looked for (a build script watching git's HEAD, #2184): nothing required anyone to ask, before that run, which of its checks
// Class A covered. This rule makes the map part of the commit: a Class B scan or test kind added to
// packages/release/deterministic-scans.mjs without an entry fails, an entry naming a Class A id that does not exist fails, and a
// proof or publish check without the cheap probe to run before it fails.

/** The string items of `export const NAME = Object.freeze([...])`, or the keys of `Object.freeze({...})`, read from source text. */
export function frozenList(text, name) {
  const m = new RegExp(`export const ${name}\\s*=\\s*Object\\.freeze\\(([\\[{])([\\s\\S]*?)[\\]}]\\)`).exec(String(text ?? ""));
  if (!m) return null;
  const re = m[1] === "[" ? /"([^"]+)"/g : /"([^"]+)"\s*:/g;
  return [...m[2].matchAll(re)].map((x) => x[1]);
}

const EXPENSIVE = /^(proof|publish|ci):/;

/** Problems: { scansText (deterministic-scans.mjs source), coverage (ci/class-a-coverage.json), ruleIds }. */
export function classACoverageProblems({ scansText, coverage, ruleIds }) {
  const out = [];
  const classA = frozenList(scansText, "CLASS_A_SCAN_PREFIXES");
  const classB = frozenList(scansText, "CLASS_B_SCAN_PREFIXES");
  const tests = frozenList(scansText, "TEST_SCAN_CLASS");
  if (!classA || !classB || !tests) return [{ subject: "deterministic-scans.mjs", problem: "packages/release/deterministic-scans.mjs no longer declares CLASS_A_SCAN_PREFIXES, CLASS_B_SCAN_PREFIXES and TEST_SCAN_CLASS as Object.freeze literals, so the later checks cannot be listed", fix: "keep them literal, or teach scripts/ci/class-a-coverage.mjs the new shape" }];
  const checks = coverage?.checks && typeof coverage.checks === "object" ? coverage.checks : {};
  const known = new Set([...classA, ...ruleIds]);
  const later = [...classB, ...tests];
  for (const id of later) if (!checks[id]) out.push({ subject: id, problem: `${id} runs after Class A (deterministic-scans.mjs) and has no entry in ci/class-a-coverage.json`, fix: `add ${id} with the Class A ids that find its failures first (classA) and what only it can find (residual)` });
  for (const [id, entry] of Object.entries(checks)) {
    if (!EXPENSIVE.test(id) && !later.includes(id)) out.push({ subject: id, problem: `ci/class-a-coverage.json lists ${id}, which is neither a Class B scan or test kind nor a proof:, publish: or ci: check`, fix: "remove it: the map only lists checks that exist" });
    if (!Array.isArray(entry?.classA)) { out.push({ subject: id, problem: `${id}: classA is not a list`, fix: "give the Class A scan or rule ids, or [] when none can" }); continue; }
    for (const a of entry.classA) if (!known.has(a)) out.push({ subject: `${id}:${a}`, problem: `${id} names ${a} as Class A coverage, but ${a} is neither a Class A scan prefix nor a preflight or app-check rule`, fix: "name an existing Class A id" });
    if (typeof entry.residual !== "string" || !entry.residual.trim()) out.push({ subject: id, problem: `${id} does not say what only it can find (residual)`, fix: "write the residual: the failures no Class A id can see" });
    if (EXPENSIVE.test(id) && (typeof entry.beforeExpensiveRun !== "string" || !entry.beforeExpensiveRun.trim())) out.push({ subject: id, problem: `${id} is an expensive check with no cheap probe to run before it (beforeExpensiveRun)`, fix: "name the probe that would show its residual on one host in minutes, before the full run" });
  }
  return out;
}
