// Tests behind a feature that is off by default never run unless the gate turns the feature on (twelve crates, 22 December 2026).
// A feature named …-live or interactive-… needs a real account or a person's desktop, so the gate does not run it.
import fs from "node:fs";
import path from "node:path";

const NEEDS_A_PERSON = /(?:^|[-_])(?:live|interactive)(?:[-_]|$)/;
const HAS_TESTS = /#\[(?:\w+::)*test\b/;

/** The features on for a crate: its defaults and those `.gate.toml` names, as its features or in an extra test, with everything they enable. */
function featuresOn(manifest, settings) {
  const command = (step) => (typeof step === "string" ? step : step.cmd ?? "");
  // A build step may run a test itself, when its feature set shares a program name with the default one.
  const ran = [...(settings?.extra_tests ?? []).map(command), ...(settings?.extra_build ?? []).map(command).filter((c) => /^cargo test\b/.test(c) && !/--no-run\b/.test(c))];
  const extra = ran.map((c) => /--features[ =](\S+)/.exec(c)?.[1]).filter(Boolean);
  const named = [settings?.features, ...extra].filter(Boolean).join(",");
  const table = manifest.features ?? {};
  const on = new Set();
  const queue = [...(table.default ?? []), ...named.split(",").map((f) => f.trim()).filter(Boolean)];
  while (queue.length) {
    const next = queue.pop();
    if (on.has(next)) continue;
    on.add(next);
    queue.push(...(table[next] ?? []));
  }
  return on;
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
    const on = featuresOn(manifest, settings[crate]);
    const off = new Map();
    const need = (feature, where) => { if (!on.has(feature) && !NEEDS_A_PERSON.test(feature)) off.set(feature, [...(off.get(feature) ?? []), where]); };
    // A test marked #[ignore] is run by hand, with what it needs.
    const runs = (f) => !own.includes(f) || !/#\[ignore\b/.test(read(f));
    for (const t of manifest.test ?? []) if (runs(`${at}/${t.path ?? `tests/${t.name}.rs`}`)) for (const f of t["required-features"] ?? []) need(f, `tests/${t.name}`);
    for (const f of own) {
      if (new RegExp(`^${at}/tests/[^/]+\\.rs$`).test(f)) for (const m of read(f).slice(0, 4000).matchAll(/^#!\[cfg\((?![^\n]*\bnot\(feature)[^\n]*?feature\s*=\s*"([^"]+)"/gm)) if (runs(f)) need(m[1], f.slice(at.length + 1));
    }
    if (own.includes(`${at}/src/lib.rs`)) for (const m of read(`${at}/src/lib.rs`).matchAll(/#\[cfg\(feature\s*=\s*"([^"]+)"\)\]\s*\n\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;/g)) {
      const tested = own.find((f) => (f === `${at}/src/${m[2]}.rs` || f.startsWith(`${at}/src/${m[2]}/`)) && f.endsWith(".rs") && HAS_TESTS.test(read(f)));
      if (tested) need(m[1], tested.slice(at.length + 1));
    }
    if (off.size) problems.push(`${crate}: the gate never runs the tests behind ${[...off].map(([f, where]) => `${f} (${where[0]})`).join(", ")}: name the feature under [workspace.${crate}] features in .gate.toml`);
  }
  return problems;
}
