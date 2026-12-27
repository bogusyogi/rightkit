// A committed JavaScript test that no .gate.toml step starts never runs, and nothing says so: on 27 December 2026 the gate started 17 of
// the 485 test files of packages/release and none of scripts/preflight.test.mjs. unrun-tests.mjs does the same for crates.
// A command this file cannot read covers nothing, so a new kind of runner is a finding until it is taught here, never a pass.
import path from "node:path";

export const NODE_TEST = /\.test\.(?:mjs|cjs|js|jsx|mts|ts|tsx)$/;
const NOT_OURS = /(?:^|\/)(?:node_modules|vendor|fixtures)\//;
// Runners that find the test files themselves; each has a test that it finds them all.
const FINDS_ALL = new Set(["packages/release/scripts/run-tests.mjs"]);

const words = (command) => [...String(command).matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((m) => m[1] ?? m[2] ?? m[3]);
const oneGlob = (glob) => glob.split(/(\*\*\/|\*)/).map((part) => (part === "**/" ? "(?:.*/)?" : part === "*" ? "[^/]*" : part.replace(/[.+?^${}()|[\]\\]/g, "\\$&"))).join("");
const braces = (glob) => { const m = /\{([^{}]*)\}/.exec(glob); return m ? m[1].split(",").flatMap((one) => braces(glob.slice(0, m.index) + one + glob.slice(m.index + m[0].length))) : [glob]; };
const globRegExp = (glob) => new RegExp(`^(?:${braces(glob).map(oneGlob).join("|")})$`);

/** The globs a vitest config names: [] when it names none, null when it selects in a way this cannot read. */
export function vitestInclude(text) {
  const code = String(text).replace(/^\s*\/\/.*$/gm, "");
  if (/\b(?:exclude|projects|testNamePattern)\s*:/.test(code)) return null;
  const all = [...code.matchAll(/\binclude\s*:\s*(\[[^\]]*\])?/g)];
  if (!all.length) return [];
  if (all.length > 1 || !all[0][1] || !/^\[(?:\s*(["'])[^"']*\1\s*,?)+\s*\]$/.test(all[0][1])) return null;
  return words(all[0][1].slice(1, -1).replaceAll(",", (c, at, whole) => (/\{[^}]*$/.test(whole.slice(0, at)) ? c : " ")));
}

/** The test files (repository paths) that one command, run in `dir`, starts. `scripts(dir)` gives a package's scripts. */
export function testsStartedBy(command, { dir, tests, scripts, vitest = () => [], seen = new Set() }) {
  const started = new Set();
  const under = tests.filter((file) => dir === "." || file.startsWith(`${dir}/`));
  const local = (file) => (dir === "." ? file : file.slice(dir.length + 1));
  for (const part of String(command).split(/&&|;/)) {
    const list = words(part);
    while (/^[A-Z_][A-Z0-9_]*=/.test(list[0] ?? "") || (list[0] === "pnpm" && list[1] === "exec")) list.splice(0, list[0] === "pnpm" ? 2 : 1);
    if (list[0] === "pnpm") {
      const name = list[1] === "run" ? list[2] : list[1];
      const script = scripts(dir)?.[name];
      if (script && !seen.has(name)) for (const file of testsStartedBy(script, { dir, tests, scripts, vitest, seen: new Set([...seen, name]) })) started.add(file);
    } else if (list[0] === "vitest" && list[1] === "run") {
      // Bare only: a name or a flag after it narrows what runs.
      const globs = (vitest(dir) ?? null)?.map(globRegExp);
      if (list.length === 2 && globs) for (const file of under) if (!globs.length || globs.some((glob) => glob.test(local(file)))) started.add(file);
    } else if (list[0] === "node") {
      const runner = list.slice(1).find((word) => FINDS_ALL.has(path.posix.join(dir, word)));
      if (runner) { for (const file of under) started.add(file); continue; }
      const at = list.indexOf("--test");
      if (at < 0 || list.some((word) => /^--test-(?:name-pattern|skip-pattern|only|shard)/.test(word))) continue;
      for (const word of list.slice(at + 1)) {
        if (word.startsWith("-")) continue;
        const plain = word.replace(/^\.\//, "");
        const matches = plain.endsWith("/") ? (file) => file.startsWith(plain) : ((re) => (file) => re.test(file))(globRegExp(plain));
        // `tsc -p tsconfig.test.json` writes src/x.test.ts to dist-test/x.test.js (or dist/test/).
        const compiled = /^(dist-test|dist\/test)\//.exec(plain)?.[1];
        for (const file of under) {
          const own = local(file);
          if (matches(own) || (compiled && own.startsWith("src/") && /\.tsx?$/.test(own) && matches(`${compiled}/${own.slice(4).replace(/\.tsx?$/, ".js")}`))) started.add(file);
        }
      }
    }
  }
  return started;
}

/** One finding per committed test file that no check and no workspace of `.gate.toml` starts. */
export function unrunNodeTests({ files, gate, read, readJson }) {
  const tests = files.filter((file) => NODE_TEST.test(file) && !NOT_OURS.test(file));
  const scripts = (dir) => readJson(path.posix.join(dir, "package.json"))?.scripts;
  const started = new Set();
  const out = [];
  const configOf = (dir) => files.find((file) => file.startsWith(`${dir}/`) && /^vite(?:st)?\.config\.[cm]?[jt]s$/.test(file.slice(dir.length + 1)));
  const vitest = (dir) => (configOf(dir) ? vitestInclude(read(configOf(dir))) : []);
  const add = (command, dir) => { for (const file of testsStartedBy(command, { dir, tests, scripts, vitest })) started.add(file); };
  for (const check of gate.check ?? []) add(check.cmd, ".");
  for (const [name, workspace] of Object.entries(gate.workspace ?? {})) {
    if (workspace.kind !== "node") continue;
    const dir = workspace.dir ?? `packages/${name}`;
    for (const step of [...(workspace.tests ?? []), ...(workspace.extra_tests ?? [])]) add(typeof step === "string" ? step : step.cmd, dir);
    if (vitest(dir) === null) out.push({ file: configOf(dir), subject: "vitest-selection", problem: `${configOf(dir)} chooses which tests vitest runs in a way this rule cannot read`, fix: "name them in one `include` list of plain strings" });
  }
  for (const file of tests) if (!started.has(file)) out.push({ file, subject: "never-run", problem: `${file} is never run: no check and no workspace of .gate.toml starts it`, fix: "start it from its workspace's tests or a [[check]] in .gate.toml, or delete it if it protects nothing" });
  return out;
}

/** An npm package that can be published and has no gate workspace: it reached npm with nothing run on it (@rightkit/i18n 0.2.2). */
export function ungatedPackages({ packages, gate }) {
  const dirs = new Set(Object.entries(gate.workspace ?? {}).map(([name, workspace]) => workspace.dir ?? `packages/${name}`));
  return [...packages].filter(([, p]) => !p.manifest.private && !dirs.has(p.dir))
    .map(([name, p]) => ({ file: p.file, subject: "no-workspace", problem: `${name} can be published but .gate.toml has no workspace for ${p.dir}, so nothing checks it first`, fix: `add [workspace.${p.dir.slice("packages/".length)}] to .gate.toml, or mark the package private` }));
}
