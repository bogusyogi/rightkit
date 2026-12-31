// G49: a published crate must hold every file its source includes. `cargo publish` packs what the manifest's `include` names and Gate builds
// the tree, so a file left out shows first in an app that no longer compiles (2026-12-31: rightkit-tauri-shell 0.10.7 had no
// assets/badge-digits.png). Reads the two literal forms: `include_bytes!("path")` and `concat!(env!("CARGO_MANIFEST_DIR"), "/path")`.
import path from "node:path";

const INCLUDE = /\binclude(?:_bytes|_str)?!\s*\(\s*(?:"([^"\\]+)"|concat!\s*\(\s*env!\s*\(\s*"CARGO_MANIFEST_DIR"\s*\)\s*,\s*"([^"\\]+)"\s*,?\s*\))/g;

/** Where the file's own test module begins: an app never compiles what follows. */
const TESTS = /^#\[cfg\((?:all\(\s*)?test\b[^\n]*\n(?:\s*#\[[^\n]*\n)*\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*\{/m;

/** A Cargo `include`/`exclude` pattern as a test of a path in the crate: gitignore's `*`, `**`, `?`, a leading and a trailing slash. */
export function cargoPattern(pattern) {
  let text = pattern.replace(/\/$/, "");
  const rooted = text.includes("/");
  text = text.replace(/^\//, "");
  const body = text.split(/(\*\*\/|\/\*\*$|\*\*|\*|\?)/).map((part) => ({ "**/": "(?:.*/)?", "/**": "/.*", "**": ".*", "*": "[^/]*", "?": "[^/]" })[part] ?? part.replace(/[.+^${}()|[\]\\]/g, "\\$&")).join("");
  const test = new RegExp(`^${rooted ? "" : "(?:.*/)?"}${body}(?:/.*)?$`);
  return (file) => test.test(file);
}

/** `crates`: [{ name, dir, include, exclude }] of the crates that are published; `files`: every tracked file; `read`: its text. */
export function packedIncludeProblems({ crates, files, read }) {
  const problems = [];
  const tracked = new Set(files);
  for (const { name, dir, include, exclude } of crates) {
    if (!include?.length && !exclude?.length) continue;
    const kept = (include?.length ? include : []).map(cargoPattern), dropped = (exclude ?? []).map(cargoPattern);
    const packed = (file) => (include?.length ? kept.some((match) => match(file)) : !dropped.some((match) => match(file)));
    for (const file of files) {
      if (!file.startsWith(`${dir}/`) || !file.endsWith(".rs")) continue;
      const own = file.slice(dir.length + 1);
      if (!packed(own) || /^(?:tests|benches|examples)\//.test(own)) continue;
      const text = read(file) ?? "";
      if (!text.includes("include")) continue;
      const tests = text.search(TESTS);
      for (const line of text.matchAll(INCLUDE)) {
        if (tests >= 0 && line.index > tests) continue;
        const wanted = line[1] !== undefined ? path.posix.join(path.posix.dirname(own), line[1]) : path.posix.join(".", line[2]);
        if (wanted.startsWith("..") || !tracked.has(`${dir}/${wanted}`) || packed(wanted)) continue;
        problems.push({ file, problem: `${file}:${text.slice(0, line.index).split("\n").length} includes ${wanted}, which the package ${name} leaves out: an app does not compile with it`, fix: `add "${wanted}" or its folder to include in ${dir}/Cargo.toml` });
      }
    }
  }
  return problems;
}
