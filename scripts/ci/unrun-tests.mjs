// Tests behind a feature that is off by default never run unless the gate turns the feature on (twelve crates, 22 December 2026).
// A feature named …-live or interactive-… needs a real account or a person's desktop, so the gate does not run it.
// The guard may sit anywhere on the way to the test: on the file (`#![cfg(...)]`), on a `mod` line in lib.rs or in any module below
// it, on a module written in the file, as `#![cfg(...)]` inside such a module, or on the test itself (23 December 2026: the rule read
// only `mod` lines of lib.rs, and five apps had tests the gate would have skipped). `all`, `any` and `not` are worked out; a cfg the
// rule cannot read on the way to a test is a finding, never a pass.
import fs from "node:fs";
import path from "node:path";

const NEEDS_A_PERSON = /(?:^|[-_])(?:live|interactive)(?:[-_]|$)/;
const TEST_ATTRIBUTE = /^(?:\w+::)*test\b/;

/** The feature sets the gate runs a crate's tests with: its defaults plus those `.gate.toml` names as its features, and one more set
 * per extra test step that names features; each with everything it enables. */
function featureSets(manifest, settings) {
  const command = (step) => (typeof step === "string" ? step : step.cmd ?? "");
  // A build step may run a test itself, when its feature set shares a program name with the default one.
  const ran = [...(settings?.extra_tests ?? []).map(command), ...(settings?.extra_build ?? []).map(command).filter((c) => /^cargo test\b/.test(c) && !/--no-run\b/.test(c))];
  const table = manifest.features ?? {};
  const closed = (names) => {
    const on = new Set();
    const queue = [...names];
    while (queue.length) {
      const next = queue.pop();
      if (on.has(next)) continue;
      on.add(next);
      queue.push(...(table[next] ?? []));
    }
    return on;
  };
  const list = (text) => String(text ?? "").split(",").map((f) => f.trim()).filter(Boolean);
  const defaults = table.default ?? [];
  return [closed([...defaults, ...list(settings?.features)]), ...ran.map((c) => /--features[ =](\S+)/.exec(c)?.[1]).filter(Boolean).map((extra) => closed([...defaults, ...list(extra)]))];
}

/** A cfg predicate as a tree: { feature }, { other } (a platform or `test`: not this rule's business), { op: all|any|not, of }.
 * null when the text is not one predicate this reads. */
export function parseCfg(text) {
  const tokens = String(text).match(/"(?:[^"\\]|\\.)*"|[A-Za-z_][A-Za-z0-9_]*|[(),=]|\S/g) ?? [];
  let at = 0;
  const predicate = () => {
    const name = tokens[at++];
    if (!/^[A-Za-z_]/.test(name ?? "")) return null;
    if (tokens[at] === "(") {
      if (!["all", "any", "not"].includes(name)) return null;
      at += 1;
      const of = [];
      while (tokens[at] !== ")") {
        const one = predicate();
        if (!one) return null;
        of.push(one);
        if (tokens[at] === ",") at += 1; else if (tokens[at] !== ")") return null;
      }
      at += 1;
      return name === "not" && of.length !== 1 ? null : { op: name, of };
    }
    if (tokens[at] === "=") {
      const value = tokens[at + 1];
      if (!/^"/.test(value ?? "")) return null;
      at += 2;
      return name === "feature" ? { feature: value.slice(1, -1) } : { other: name };
    }
    return name === "feature" ? null : { other: name };
  };
  const tree = predicate();
  return tree && at === tokens.length ? tree : null;
}
/** Can the predicate hold with these features on? true, false, or null when a platform or `test` decides it. */
function holds(tree, on) {
  if ("feature" in tree) return on(tree.feature);
  if ("other" in tree) return null;
  const parts = tree.of.map((part) => holds(part, on));
  if (tree.op === "not") return parts[0] === null ? null : !parts[0];
  if (tree.op === "all") return parts.includes(false) ? false : parts.includes(null) ? null : true;
  return parts.includes(true) ? true : parts.includes(null) ? null : false;
}
/** The features the predicate wants on (`negated` false) or wants off (`negated` true). */
const featuresOf = (tree, negated = false) => ("feature" in tree ? [{ feature: tree.feature, off: negated }] : "other" in tree ? [] : tree.of.flatMap((part) => featuresOf(part, negated !== (tree.op === "not"))));

/** The pieces of a Rust file this rule reads, in order: attributes, `mod` and `fn` words, braces, semicolons and `include!` of a Rust
 * file, with comments, strings and character literals skipped. */
function pieces(text) {
  const out = [];
  let line = 1;
  let i = 0;
  const skipString = () => { i += 1; while (i < text.length && text[i] !== '"') { if (text[i] === "\\") i += 1; if (text[i] === "\n") line += 1; i += 1; } i += 1; };
  while (i < text.length) {
    const c = text[i];
    if (c === "\n") { line += 1; i += 1; continue; }
    if (text.startsWith("//", i)) { while (i < text.length && text[i] !== "\n") i += 1; continue; }
    if (text.startsWith("/*", i)) { const end = text.indexOf("*/", i + 2); const stop = end === -1 ? text.length : end + 2; line += text.slice(i, stop).split("\n").length - 1; i = stop; continue; }
    const raw = /^b?r(#*)"/.exec(text.slice(i, i + 40));
    if (raw && !/[A-Za-z0-9_]/.test(text[i - 1] ?? "")) {
      const close = `"${raw[1]}`; const end = text.indexOf(close, i + raw[0].length); const stop = end === -1 ? text.length : end + close.length;
      line += text.slice(i, stop).split("\n").length - 1; i = stop; continue;
    }
    if (c === '"') { skipString(); continue; }
    if (c === "'") { const m = /^'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\])'/.exec(text.slice(i, i + 14)); i += m ? m[0].length : 1; continue; }
    if (c === "#" && (text[i + 1] === "[" || text.startsWith("![", i + 1))) {
      const inner = text[i + 1] === "!"; const open = i + (inner ? 2 : 1); let depth = 0; let j = open; const startLine = line;
      for (; j < text.length; j++) {
        if (text[j] === '"') { const keep = i; i = j; skipString(); j = i - 1; i = keep; continue; }
        if (text[j] === "[") depth += 1; else if (text[j] === "]") { depth -= 1; if (depth === 0) break; }
      }
      const body = text.slice(open + 1, j);
      out.push({ kind: "attribute", inner, body: body.trim(), line: startLine });
      line += text.slice(i, j + 1).split("\n").length - 1; i = j + 1; continue;
    }
    if (c === "{" || c === "}" || c === ";") { out.push({ kind: c, line }); i += 1; continue; }
    if (/[A-Za-z_]/.test(c)) {
      const word = /^[A-Za-z_][A-Za-z0-9_]*/.exec(text.slice(i, i + 80))[0];
      if (word === "mod") { const m = /^mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*([;{])/.exec(text.slice(i, i + 200)); if (m) out.push({ kind: "mod", name: m[1], block: m[2] === "{", line }); }
      else if (word === "fn") out.push({ kind: "fn", line });
      else if (word === "include") { const m = /^include!\s*\(\s*"([^"]+\.rs)"\s*\)/.exec(text.slice(i, i + 300)); if (m) out.push({ kind: "include", file: m[1], line }); }
      i += word.length; continue;
    }
    i += 1;
  }
  return out;
}

/** Every test reachable from `roots` (files with the guards that already apply to them), each with the cfg texts on the way to it:
 * [{ file, line, guards: [{ text, file, line }] }]. A test marked #[ignore] is run by hand, with what it needs, and is left out. */
export function guardedTests({ roots, exists, read }) {
  const tests = [];
  const seen = new Set();
  const walk = (file, guards, isRoot) => {
    if (seen.has(file) || !exists(file)) return;
    seen.add(file);
    const dir = path.posix.dirname(file); const stem = path.posix.basename(file, ".rs");
    const below = isRoot || stem === "mod" ? dir : `${dir}/${stem}`;
    const cfgOf = (list) => list.filter((a) => /^cfg\s*\(/.test(a.body)).map((a) => ({ text: a.body.replace(/^cfg\s*\(/, "").replace(/\)\s*$/, ""), file, line: a.line }));
    // One entry per open brace: the guards it adds and, for a module written here, its name.
    const blocks = [];
    const fileGuards = [...guards];
    let pending = [];
    let modOpen = null;
    for (const piece of pieces(read(file))) {
      const here = () => [...fileGuards, ...blocks.flatMap((b) => b.guards)];
      if (piece.kind === "attribute") {
        if (piece.inner) { const target = blocks.length ? blocks.at(-1).guards : fileGuards; target.push(...cfgOf([piece])); } else pending.push(piece);
      } else if (piece.kind === "mod") {
        if (piece.block) { modOpen = piece.name; continue; }
        const named = pending.map((a) => /^path\s*=\s*"([^"]+)"/.exec(a.body)?.[1]).find(Boolean);
        const inline = blocks.map((b) => b.name).filter(Boolean);
        const base = [below, ...inline].join("/");
        const next = [...here(), ...cfgOf(pending)];
        if (named) walk(path.posix.normalize(`${inline.length ? base : dir}/${named}`), next, false);
        else { walk(`${base}/${piece.name}.rs`, next, false); walk(`${base}/${piece.name}/mod.rs`, next, false); }
      } else if (piece.kind === "include") {
        walk(path.posix.normalize(`${dir}/${piece.file}`), here(), true);
      } else if (piece.kind === "fn") {
        if (pending.some((a) => TEST_ATTRIBUTE.test(a.body)) && !pending.some((a) => /^ignore\b/.test(a.body))) tests.push({ file, line: piece.line, guards: [...here(), ...cfgOf(pending)] });
        pending = [];
      } else if (piece.kind === "{") {
        blocks.push({ guards: cfgOf(pending), name: modOpen }); modOpen = null; pending = [];
      } else if (piece.kind === "}") {
        blocks.pop(); pending = [];
      } else pending = [];
    }
  };
  for (const root of roots) walk(root.file, root.guards ?? [], true);
  return tests;
}

/** One line per crate whose committed tests the gate would leave out. `files` are the repository's tracked paths. */
export function unrunTests({ root, files, parseToml, read = (f) => fs.readFileSync(path.join(root, f), "utf8") }) {
  const settings = parseToml(read(".gate.toml")).workspace ?? {};
  const crates = new Map();
  for (const f of files) { const m = /^crates\/([^/]+)\//.exec(f); if (m) crates.set(m[1], [...(crates.get(m[1]) ?? []), f]); }
  const problems = [];
  for (const [crate, own] of crates) {
    const at = `crates/${crate}`;
    if (!own.includes(`${at}/Cargo.toml`)) continue;
    const manifest = parseToml(read(`${at}/Cargo.toml`));
    const sets = featureSets(manifest, settings[crate]);
    const on = new Set(sets.flatMap((set) => [...set]));
    const has = new Set(own);
    const required = new Map((manifest.test ?? []).map((t) => [`${at}/${t.path ?? `tests/${t.name}.rs`}`, (t["required-features"] ?? []).map((f) => ({ text: `feature = "${f}"`, file: `${at}/Cargo.toml`, line: 0 }))]));
    const roots = [
      ...[manifest.lib?.path ?? "src/lib.rs", "src/main.rs", ...(manifest.bin ?? []).map((b) => b.path).filter(Boolean)].map((f) => ({ file: `${at}/${f}` })),
      ...own.filter((f) => new RegExp(`^${at}/src/bin/(?:[^/]+\\.rs|[^/]+/main\\.rs)$`).test(f)).map((file) => ({ file })),
      // A whole test file marked #[ignore] anywhere is run by hand, as before.
      ...own.filter((f) => new RegExp(`^${at}/tests/[^/]+\\.rs$`).test(f) || required.has(f)).filter((f) => !/#\[ignore\b/.test(read(f))).map((file) => ({ file, guards: required.get(file) ?? [] })),
    ];
    const off = new Map();
    const mustBeOff = new Map();
    const unread = [];
    for (const test of guardedTests({ roots, exists: (f) => has.has(f), read })) {
      const where = test.file.slice(at.length + 1);
      const trees = test.guards.map((g) => ({ ...g, tree: parseCfg(g.text) }));
      const bad = trees.find((g) => !g.tree);
      if (bad) { unread.push(`${bad.file.slice(at.length + 1)}:${bad.line} cfg(${bad.text.replace(/\s+/g, " ")})`); continue; }
      const stopped = (isOn) => trees.some((g) => holds(g.tree, isOn) === false);
      // It runs when one of the gate's feature sets lets it through. Off only because of a feature that needs a person: meant.
      if (sets.some((set) => !stopped((f) => set.has(f) || NEEDS_A_PERSON.test(f)))) continue;
      const base = (f) => sets[0].has(f) || NEEDS_A_PERSON.test(f);
      for (const g of trees) {
        if (holds(g.tree, base) !== false) continue;
        for (const { feature, off: wantsOff } of featuresOf(g.tree)) {
          if (!wantsOff && !on.has(feature) && !NEEDS_A_PERSON.test(feature) && !off.has(feature)) off.set(feature, where);
          if (wantsOff && sets[0].has(feature) && !mustBeOff.has(feature)) mustBeOff.set(feature, where);
        }
      }
    }
    if (mustBeOff.size) problems.push(`${crate}: the gate never runs the tests that need ${[...mustBeOff].map(([f, where]) => `${f} off (${where})`).join(", ")}: add an extra_tests step under [workspace.${crate}] in .gate.toml that runs them without it`);
    if (off.size) problems.push(`${crate}: the gate never runs the tests behind ${[...off].map(([f, where]) => `${f} (${where})`).join(", ")}: name the feature under [workspace.${crate}] features in .gate.toml`);
    if (unread.length) problems.push(`${crate}: a cfg on the way to a test cannot be read, so the rule cannot tell whether the gate runs it: ${[...new Set(unread)].slice(0, 5).join("; ")}: write it with feature = "...", all(...), any(...) and not(...)`);
  }
  return problems;
}
