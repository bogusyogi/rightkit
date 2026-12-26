// G39: a changelog entry that says Breaking needs a version number that says so too. Cargo and npm take 0.y.z as compatible with every
// later 0.y (and x.y.z with every later x), so a breaking change under such a number reaches a published dependent on its next lock
// update (2026-12-23: rightkit-context-runtime 0.1.12, rightkit-dictation-core 0.3.15 and rightkit-dictation-models 0.3.8 all said
// Breaking over a patch number, and published crates would have stopped compiling; bogusyogi/rightkit#2521).
// Dependency-free: the preflight runs with no node_modules.

const triple = (v) => { const m = /^v?(\d+)\.(\d+)\.(\d+)/.exec(String(v ?? "").trim()); return m ? m.slice(1).map(Number) : null; };
const newer = (a, b) => { for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] > b[i]; return false; };

/** True when a caret requirement on `from` also takes `to`: the number tells a dependent that nothing breaks. */
export function compatibleBump(from, to) {
  const a = triple(from), b = triple(to);
  if (!a || !b) return false;
  if (a[0] || b[0]) return a[0] === b[0];
  if (a[1] || b[1]) return a[1] === b[1];
  return a[2] === b[2];
}

const DENIED = /\bbreaking(?:\s+changes?)?[*_]*\s*:?[*_]*\s*(?:none\b|(?:no|nothing)\s*[.!]?[*_]*\s*$)/i;
const NEGATED = /\b(?:not|non|no|nothing|without|never)(?:\s+an?)?(?:[-\s]+(?:source|api|semver))?[-\s]+[*_]*$/i;
const MARKS = [
  /^(?:\s*[-*+]\s+|\s*#{3,6}\s+)[*_]*(breaking)\b/gi, // an entry or a sub-heading that opens with it
  /^\s*[*_]*(Breaking)\b/g, // a paragraph that opens with it; a wrapped line has it in lower case
  /[(,;:]\s*[*_]*(breaking)\b(?!\s+(?:the|an?|it|out|up|down)\b)/gi, // "Changed (breaking for literals)", "Changed, breaking for hosts"
  /[.!?][*_]*\s+[*_]*(Breaking)\b/g, // a later sentence of the entry
  /(?<![\w-])(BREAKING)\b/g,
  /\bsource[-\s](breaking)\b/gi,
  /\b(?:is|are)\s+(?:an?\s+)?(?:[\w-]+[-\s])?(breaking)(?:\s+(?:change|release|minor|for|to|too)\b|[.,;:)]|$)/gi,
];

/** True when a changelog line marks a breaking change, in any of the ways this repository's changelogs do. "Breaking: none" and "not breaking" do not. */
export function saysBreaking(line) {
  if (DENIED.test(line)) return false;
  return MARKS.some((mark) => [...line.matchAll(mark)].some((m) => !NEGATED.test(line.slice(0, m.index + m[0].length - m[1].length))));
}

/** The Breaking entries of every section newer than `published` (a section without a number, such as Unreleased, is newer while it stands above the published one). */
export function breakingEntries(changelog, published, versionUnchanged = false) {
  const last = triple(published), out = [];
  const lines = String(changelog ?? "").split(/\r?\n/);
  const shipped = new Set();
  // A frozen changelog can repeat a shipped bullet under Unreleased. Only match
  // complete, single-line bullets in the exact release. Never match headings,
  // wrapped entries, a different release, or a package with a new version.
  const bullet = (i) => /^[-*+] .+[.!?]$/.test(lines[i]) && /^(?:\s*$|[-*+] |## )/.test(lines[i + 1] ?? "");
  let open = false, reached = false, version = null, fence = false;
  for (const [i, line] of lines.entries()) {
    if (/^\s*(?:```|~~~)/.test(line)) fence = !fence;
    if (fence) continue;
    const head = /^##\s+\[?(.*)$/.exec(line);
    if (head) { const v = triple(head[1]); version = v ? v.join(".") : head[1].trim(); if (v && last && !newer(v, last)) reached = true; open = v ? !last || newer(v, last) : !reached; }
    if (versionUnchanged && version === published && bullet(i)) shipped.add(line);
    if (open && saysBreaking(line)) out.push({ line: i + 1, version, text: line.trim() });
  }
  return out.filter(({ line, version }) => version !== "Unreleased" || !bullet(line - 1) || !shipped.has(lines[line - 1]));
}

/**
 * One problem per unit whose unpublished changelog sections say Breaking while its version is compatible with the last published one.
 * `units` holds { name, version, file, changelog }; `published` maps a name to the version the feed's registry record gives it. A unit
 * the record does not know was never published, so no dependent can take it by accident.
 */
export function breakingVersionProblems({ units, published }) {
  const out = [];
  for (const { name, version, file, changelog } of units) {
    const last = published[name];
    if (!last || !compatibleBump(last, version)) continue;
    const found = breakingEntries(changelog, last, version === last);
    if (!found.length) continue;
    const [major, minor] = triple(last);
    const next = major ? `${major + 1}.0.0` : `0.${minor + 1}.0`;
    out.push({ file, subject: name, problem: `${file}:${found[0].line}: ${name} ${version} says Breaking (${found.length} ${found.length === 1 ? "entry" : "entries"} since the published ${last}), but ${version} counts as compatible with ${last}: "${found[0].text.slice(0, 120)}"`, fix: `raise ${name} to ${next} and every requirement on it, or make the change compatible and correct the entry` });
  }
  return out;
}
