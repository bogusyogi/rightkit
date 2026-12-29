// G32: no crate an app ships reads a release-switch selector (ci/release-switch-names.json `denyNames`) in its
// non-test source. Gate 0.6.97 Tier 1 t8 (bogusyogi/rightkit#2003) refused pulse-hub.exe at package because rightkit-control
// 0.6.0-0.6.2 read RIGHTKIT_QA_HIDDEN in service/session.rs; every app that ships the crate would have been refused the same way,
// and only a built binary showed it. This rule finds it in RightKit's own source, before a release.
//
// Reads only: `env::var`, `env::var_os`, `option_env!` or `env!` of the name, as a string literal or through a `const` that holds it.
// A declaration or re-export of a name nothing reads is not a read (HeardRight's closure check, 2026-12-03: rightkit-roots and
// rightkit-daemon only declare RIGHTKIT_SUITE_ROOT). An entry written `NAME=value` selects one value, not the name, and is left to
// the binary scan. QA tooling never ships in a release build and is not judged: rightkit-qa and rightkit-qa-driver.

export const QA_TOOLING = Object.freeze(["rightkit-qa", "rightkit-qa-core", "rightkit-qa-desktop", "rightkit-qa-media-browser", "rightkit-qa-driver"]);

const CRATE_SOURCE = /^crates\/([^/]+)\/src\/(.+\.rs)$/;
const TEST_SOURCE = /(^|\/)(tests?|test_[^/]*|[^/]*_tests?)\.rs$|(^|\/)tests\//;

/** The deny-listed names a read is judged against (entries with `=` are values, not names). */
export function denyNamesOf(registry) {
  const list = Array.isArray(registry?.denyNames) ? registry.denyNames : [];
  return new Set(list.map((e) => (typeof e === "string" ? e : e?.name)).filter((n) => typeof n === "string" && n && !n.includes("=")));
}

/** The source with comments and string contents of comments removed, and everything from the first `#[cfg(test)]` item on cut. */
export function releaseCode(text) {
  let out = String(text ?? "").replace(/\/\*[\s\S]*?\*\//g, (m) => m.replace(/[^\n]/g, " "));
  out = out.split("\n").map((line) => {
    // A `//` outside a string literal starts a comment.
    let inStr = false;
    for (let i = 0; i < line.length; i++) {
      const c = line[i];
      if (c === "\\" && inStr) { i++; continue; }
      if (c === '"') inStr = !inStr;
      else if (!inStr && c === "/" && line[i + 1] === "/") return line.slice(0, i);
    }
    return line;
  }).join("\n");
  const cut = out.search(/#\[cfg\(test\)\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+/);
  return cut >= 0 ? out.slice(0, cut) : out;
}

/**
 * Judge one crate source file. Returns [{ name, line, how }] for each read of a deny-listed name.
 * `consts` maps const identifiers declared anywhere in the crate to the name they hold.
 */
export function selectorReads(code, deny, consts = new Map()) {
  const out = [];
  const call = /\b(?:(?:std::)?env::(?:var|var_os)|var_os|option_env!|env!)\s*\(\s*([^),]+)/g;
  for (const m of code.matchAll(call)) {
    const arg = m[1].trim();
    const literal = arg.match(/^"([^"]*)"$/)?.[1];
    const ident = literal === undefined ? arg.replace(/^&/, "").split("::").pop().trim() : null;
    const name = literal !== undefined ? literal : consts.get(ident);
    if (name && deny.has(name)) out.push({ name, line: code.slice(0, m.index).split("\n").length, how: literal !== undefined ? "literal" : `const ${ident}` });
  }
  return out;
}

/** `const NAME: &str = "VALUE";` declarations in release code. */
export function stringConsts(code) {
  const out = new Map();
  for (const m of code.matchAll(/\bconst\s+([A-Z_][A-Z0-9_]*)\s*:\s*&(?:'static\s+)?str\s*=\s*"([^"]*)"/g)) out.set(m[1], m[2]);
  return out;
}

/** Problems for the whole tree: `files` are repo-relative paths, `read(file)` returns the text. */
export function releaseSwitchReadProblems({ files, read, registry }) {
  const deny = denyNamesOf(registry);
  if (!deny.size) return [];
  const byCrate = new Map();
  for (const file of files) {
    const m = file.match(CRATE_SOURCE);
    if (!m || QA_TOOLING.includes(m[1]) || TEST_SOURCE.test(m[2])) continue;
    if (!byCrate.has(m[1])) byCrate.set(m[1], []);
    byCrate.get(m[1]).push(file);
  }
  const problems = [];
  for (const [crate, list] of byCrate) {
    const code = new Map(list.map((f) => [f, releaseCode(read(f))]));
    const consts = new Map();
    for (const text of code.values()) for (const [k, v] of stringConsts(text)) consts.set(k, v);
    for (const [file, text] of code) {
      for (const r of selectorReads(text, deny, consts)) {
        problems.push({ subject: crate, file, line: r.line, name: r.name, problem: `${file}:${r.line} reads the release-switch selector ${r.name} (${r.how}) in release code; every app that ships ${crate} is refused at package (release-switch-names)` });
      }
    }
  }
  return problems;
}
