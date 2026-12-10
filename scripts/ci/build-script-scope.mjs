// G35: a build script reads and watches only its own crate. A build script that runs git, names `.git`, climbs out of its crate
// with `.parent()`/`ancestors()`, or watches a path outside it (`rerun-if-changed=../...` or an absolute path) makes the crate
// depend on the checkout around it: rightkit-context-runtime 0.1.6 guessed RightKit's root from a `crates/` parent and watched
// git's HEAD, so every commit rebuilt it and everything above it. Only the R2.2 step 4 proof's leaf check showed it, after a 3 h
// 47 min cold build (bogusyogi/rightkit#2118, #2184). This rule finds the pattern in the file, before any compile.
//
// It reads text, so it is deliberately wide: every hit is either fixed or recorded in ci/build-script-scope.json with the reason
// it is safe and the sha256 of the build script it was reviewed at. Any change to that build script makes the record stale, and
// the rule fails again until the record is reviewed and re-pinned. Vendored third-party build scripts (vendor/) are not judged.

const BUILD_SCRIPT = /(^|\/)build\.rs$/;
const NOT_OURS = /^(vendor|node_modules)\/|\/(target|node_modules)\//;

/** The build script's text with `//` and block comments blanked (string contents are kept: a `.git` literal is a finding). */
function code(text) {
  let out = String(text ?? "").replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "));
  return out.split("\n").map((line) => {
    let inStr = false;
    for (let i = 0; i < line.length; i++) {
      const c = line[i];
      if (c === "\\" && inStr) { i++; continue; }
      if (c === '"') inStr = !inStr;
      else if (!inStr && c === "/" && line[i + 1] === "/") return line.slice(0, i);
    }
    return line;
  }).join("\n");
}

const PATTERNS = [
  { kind: "git", test: /Command::new\(\s*"git"\s*\)|"\.git"|\.git\/|"--git-path"|"rev-parse"/, why: "runs git or reads git's own files, so the crate depends on the checkout's history: a commit can rebuild it" },
  { kind: "climbs", test: /\.parent\(\)|\.ancestors\(\)/, why: "climbs out of its crate with .parent()/.ancestors(), so what it reads or watches depends on where the crate sits" },
  { kind: "watches-outside", test: /rerun-if-changed=(?:\.\.[\\/]|\/|[A-Za-z]:[\\/])/, why: "watches a path outside its crate (rerun-if-changed=../ or an absolute path)" },
];

/** Findings for one build script's text: [{ kind, line, why }]. */
export function buildScriptFindings(text) {
  const lines = code(text).split("\n");
  const out = [];
  for (const p of PATTERNS) {
    const at = lines.findIndex((l) => p.test.test(l));
    if (at >= 0) out.push({ kind: p.kind, line: at + 1, why: p.why });
  }
  return out;
}

/**
 * Problems over a tree: { files, read(file) -> text, sha256(text) -> hex, exceptions }. `exceptions` is ci/build-script-scope.json:
 * { "exceptions": [{ "file", "sha256", "kinds": [...], "reason" }] }.
 */
export function buildScriptScopeProblems({ files, read, sha256, exceptions }) {
  const records = new Map((exceptions?.exceptions ?? []).map((e) => [e.file, e]));
  const out = [];
  const seen = new Set();
  for (const file of files) {
    if (!BUILD_SCRIPT.test(file) || NOT_OURS.test(file)) continue;
    const text = read(file);
    const found = buildScriptFindings(text);
    if (!found.length) continue;
    seen.add(file);
    const record = records.get(file);
    const digest = sha256(text);
    const kinds = found.map((f) => f.kind);
    if (record && record.sha256 === digest && kinds.every((k) => (record.kinds ?? []).includes(k)) && String(record.reason ?? "").trim()) continue;
    const where = found.map((f) => `${f.kind} at line ${f.line}: ${f.why}`).join("; ");
    out.push(record
      ? { file, subject: file, problem: `${file} changed since its ci/build-script-scope.json record was reviewed (recorded ${String(record.sha256).slice(0, 12)}, now ${digest.slice(0, 12)}, kinds now ${kinds.join(",")}): ${where}`, fix: `re-review it; if it still reads and watches only what the record says, set sha256 to ${digest} and kinds to ${JSON.stringify(kinds)}` }
      : { file, subject: file, problem: `${file} ${where}`, fix: `read and watch only the crate's own files and named environment variables; if the pattern is safe, record it in ci/build-script-scope.json with the reason, kinds ${JSON.stringify(kinds)} and sha256 ${digest}` });
  }
  for (const [file] of records) {
    if (!seen.has(file)) out.push({ file: "ci/build-script-scope.json", subject: file, problem: `ci/build-script-scope.json records ${file}, which has no finding any more (or is gone)`, fix: `remove its record: the list only shrinks` });
  }
  return out;
}
