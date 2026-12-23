import crypto from "node:crypto";
import { existsSync, mkdirSync, readdirSync, readFileSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import { spawnSync } from "./background-process.mjs";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import test from "node:test";
import fsModule from "node:fs";
import path from "node:path";
import {
  CLASS_A_SCAN_PREFIXES, CLASS_B_SCAN_PREFIXES, canonicalJson, fileScanCache, inheritedEnvDigest, requiredScanIds, scanCacheKey, checkArgs, clippyArgs, digestScanSet, docArgs, fmtCheckArgs,
  defaultSpawn, deterministicScansEnabled, metadataArgs, planScans, resolveInvocation, runScans, scanClassOf, scanDeferrals, scanFailures,
  CHECKER_CLOSURE_FILES, CHECKER_IDENTITY, checkerIdentityOf, TSC_PROJECT, writeTscProject, everyFailure, cargoReadTargetDir } from "./deterministic-scans.mjs";
import { requiredScanProblems } from "./scan-digest.mjs";
import { allFeatureNamesOf } from "./feature-coverage.mjs";
import { compileLaunch } from "./class-a-launch-guard.mjs";
import * as scansModule from "./deterministic-scans.mjs";

// Read off the module so a test of a function that does not exist yet fails on its own, not with an import error for the whole file.
const { scriptBrokerCall, PINNED_SCAN_TOOLS = {}, pinnedVersionProblem } = scansModule;

const CONTENT = path.join(path.sep, "c", "rustright");
const LIVE = path.join(path.sep, "l", "rustright");
const norm = (p) => p.replaceAll("\\", "/");

function fakeFs(contentFiles, liveFiles = {}) {
  const content = new Map(Object.entries(contentFiles).map(([k, v]) => [norm(path.join(CONTENT, k)), v]));
  const live = new Map(Object.entries(liveFiles).map(([k, v]) => [norm(path.join(LIVE, k)), v]));
  const all = new Map([...content, ...live]);
  return {
    exists: (p) => all.has(norm(p)) || [...all.keys()].some((k) => k.startsWith(`${norm(p)}/`)),
    readFile: (p) => { const v = all.get(norm(p)); if (v === undefined) throw new Error(`ENOENT ${p}`); return v; },
    realpath: (p) => p,
  };
}

const crateFiles = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n',
  "crates/foo/Cargo.toml": 'edition = "2024"\nversion = "1.2.3"\nlicense = "MIT"\n',
  "crates/foo/CHANGELOG.md": "## 1.2.3\n- x\n",
  "crates/foo/src/lib.rs": "pub fn f() {}\n",
  // A valid, empty advisory-exception set (packages/release/advisory-exceptions.mjs).
  "ci/advisory-exceptions.json": JSON.stringify({ schema: 1, exceptions: [] }),
  "deny.toml": '[advisories]\nunmaintained = "workspace"\nyanked = "deny"\nignore = []\n',
  ".cargo/audit.toml": "[advisories]\nignore = []\n",
  "Cargo.lock": "version = 4\n",
};
const planFor = (changed, extra = {}, opts = {}) => {
  const fs = fakeFs({ ...crateFiles, ...extra }, { ...crateFiles, ...extra });
  return { fs, plan: planScans({ changed, contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32", ...opts }) };
};
// Cargo commands carry `--profile release --target <triple>`; checked here, then taken out so the rest is compared as before.
const withoutReleaseOutput = (args) => {
  assert.deepEqual(args.slice(2, 5), ["--profile", "release", "--target"]);
  assert.match(args[5], /-pc-windows-msvc$/);
  return [...args.slice(0, 2), ...args.slice(6)];
};
const ids = (plan, cls) => plan.scans.filter((s) => !cls || s.class === cls).map((s) => s.id);
const realpathTmp = (t, prefix) => { const d = fsModule.realpathSync(mkdtempSync(path.join(os.tmpdir(), prefix))); t.after(() => rmSync(d, { recursive: true, force: true })); return d; };

test("plan: a changed crate selects class A and class B scans, through rustright cargo", () => {
  const { plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const a = ids(plan, "A"); const b = ids(plan, "B");
  for (const id of ["rustfmt:2024", "toml-parse", "cargo-metadata", "cargo-deny", "cargo-audit", "changelog-version:foo", "license", "secret-scan"]) assert.ok(a.includes(id), `class A has ${id}`);
  for (const id of ["clippy:foo", "doc:foo", "test:rust:foo"]) assert.ok(b.includes(id), `class B has ${id}`);
  assert.ok(!b.some((id) => id.startsWith("check-features:foo")), "a crate that declares no feature owes no second all-features compile");
  assert.ok(!b.includes("check:foo"), "default clippy already type-checks every target: no separate default check");
  for (const s of plan.scans.filter((s) => s.tool === "rustright")) assert.equal(s.args[0], "cargo", `${s.id} runs through rustright cargo`);
  const doc = plan.scans.find((s) => s.id === "doc:foo");
  assert.ok(doc.args.includes("doc") && doc.args.includes("--no-deps") && doc.args.includes("--lib"));
  assert.equal(doc.env.RUSTDOCFLAGS, "-D warnings", "rustdoc warnings are errors");
  assert.match(plan.scans.find((s) => s.id === "clippy:foo").command, /-D warnings$/);
});

test("plan: class split is total and every id maps to its class", () => {
  const { plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml", "scripts/x.mjs", "a.json"], { "scripts/x.mjs": "", "a.json": "{}" });
  for (const s of plan.scans) assert.equal(scanClassOf(s.id, s), s.class, `${s.id} class`);
  assert.equal(scanClassOf("clippy:x"), "B");
  assert.equal(scanClassOf("secret-scan"), "A");
  assert.equal(scanClassOf("mystery"), null);
  assert.equal(CLASS_A_SCAN_PREFIXES.filter((p) => CLASS_B_SCAN_PREFIXES.includes(p)).length, 0);
});

test("plan: a tsc row whose package depends on a workspace sibling (any spec) checks through the generated project; one without keeps its own tsconfig", () => {
  const extra = {
    "packages/a/package.json": JSON.stringify({ name: "@x/a", license: "MIT", dependencies: { "@x/b": "^1.0.0" } }), "packages/a/tsconfig.json": "{}",
    "packages/b/package.json": JSON.stringify({ name: "@x/b", license: "MIT", peerDependencies: { react: "^19" } }), "packages/b/tsconfig.json": "{}",
    "packages/c/package.json": JSON.stringify({ name: "@x/c", license: "MIT", devDependencies: { "@x/c": "workspace:*", typescript: "^7" } }), "packages/c/tsconfig.json": "{}",
  };
  const listDir = (d) => (norm(d).endsWith("/packages") ? ["a", "b", "c"] : []);
  const { plan } = planFor(Object.keys(extra), extra, { listDir });
  const a = scanOf(plan, "tsc:a");
  assert.deepEqual(a.args, ["exec", "tsc", "--noEmit", "-p", TSC_PROJECT]);
  for (const id of ["tsc:a", "tsc:b", "tsc:c"]) assert.equal(compileLaunch("tsc", scanOf(plan, id).args.slice(2)), null, `${id}: the class A launch guard sees no emitting compile`);
  assert.deepEqual(a.tscWorkspace, ["packages/b"], "only the siblings the package declares are mapped");
  for (const id of ["tsc:b", "tsc:c"]) {
    assert.deepEqual(scanOf(plan, id).args, ["exec", "tsc", "--noEmit", "-p", "tsconfig.json"], `${id}: no workspace sibling (a self reference is not one)`);
    assert.equal(scanOf(plan, id).tscWorkspace, undefined, id);
  }
});

test("writeTscProject: maps each sibling's dist-typed exports to its committed source, extends the package's tsconfig, emits nothing; refuses an export with no source", (t) => {
  const root = realpathTmp(t, "rk-tscproj-");
  const put = (rel, body) => { mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); writeFileSync(path.join(root, rel), body); };
  put("packages/a/package.json", JSON.stringify({ name: "@x/a" })); put("packages/a/tsconfig.json", "{}");
  put("packages/b/package.json", JSON.stringify({ name: "@x/b", exports: { ".": { types: "./dist/index.d.ts", import: "./dist/index.js" }, "./react": { types: "./dist/react.d.ts" }, "./ui": { types: "./dist/ui.d.ts" }, "./b.css": "./b.css", "./raw": { import: "./raw.js" } } }));
  put("packages/b/src/index.ts", ""); put("packages/b/src/react.tsx", ""); put("packages/b/src/ui/index.ts", "");
  put("node_modules/@types/node/index.d.ts", "");
  const made = writeTscProject({ contentRoot: root, packageDir: path.join(root, "packages/a"), workspace: ["packages/a", "packages/b"], tmpdir: realpathTmp(t, "rk-tscproj-out-") });
  t.after(() => rmSync(made.dir, { recursive: true, force: true }));
  const config = JSON.parse(readFileSync(made.file, "utf8"));
  assert.equal(config.extends, path.join(root, "packages/a", "tsconfig.json"));
  assert.equal(config.compilerOptions.noEmit, true);
  assert.equal(config.compilerOptions.rootDir, root);
  assert.equal(config.compilerOptions.typeRoots[0], path.join(root, "node_modules", "@types"), "the @types chain starts where the package's own tsconfig would look");
  assert.ok(config.compilerOptions.typeRoots.every((d) => d.endsWith(path.join("node_modules", "@types"))));
  assert.deepEqual(config.compilerOptions.paths, {
    "@x/b": [path.join(root, "packages/b/src/index.ts")],
    "@x/b/react": [path.join(root, "packages/b/src/react.tsx")],
    "@x/b/ui": [path.join(root, "packages/b/src/ui/index.ts")],
  }, "the package itself, a non-type export and an export without dist types are not mapped");
  assert.equal(made.file.startsWith(root), false, "the project is written outside the checked tree");
  rmSync(path.join(root, "packages/b/src/ui/index.ts"));
  assert.throws(() => writeTscProject({ contentRoot: root, packageDir: path.join(root, "packages/a"), workspace: ["packages/b"], tmpdir: realpathTmp(t, "rk-tscproj-out-") }), /@x\/b exports \.\/ui with types \.\/dist\/ui\.d\.ts, and packages\/b\/src has no committed source for it/);
  put("packages/b/package.json", "{ not json");
  assert.throws(() => writeTscProject({ contentRoot: root, packageDir: path.join(root, "packages/a"), workspace: ["packages/b"], tmpdir: realpathTmp(t, "rk-tscproj-out-") }), /packages\/b\/package\.json/);
});

test("tsc project: a subpath pattern export maps onto the same pattern in src, and types under one export condition are read", (t) => {
  const root = realpathTmp(t, "rk-tscproj-pattern-");
  const put = (rel, body) => { mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); writeFileSync(path.join(root, rel), body); };
  put("packages/a/package.json", JSON.stringify({ name: "@x/a" })); put("packages/a/tsconfig.json", "{}");
  put("packages/b/package.json", JSON.stringify({ name: "@x/b", exports: {
    "./*": { types: "./dist/*.d.ts", import: "./dist/*.js" },
    "./testing": { development: { types: "./dist/testing.d.ts", import: "./dist/testing.js" }, default: null },
  } }));
  put("packages/b/src/testing.ts", "");
  const made = writeTscProject({ contentRoot: root, packageDir: path.join(root, "packages/a"), workspace: ["packages/a", "packages/b"], tmpdir: realpathTmp(t, "rk-tscproj-out-") });
  t.after(() => rmSync(made.dir, { recursive: true, force: true }));
  const { paths } = JSON.parse(readFileSync(made.file, "utf8")).compilerOptions;
  assert.deepEqual(paths["@x/b/*"], ["src/*.ts", "src/*.tsx", "src/*/index.ts", "src/*/index.tsx"].map((f) => path.join(root, "packages/b", f)));
  assert.deepEqual(paths["@x/b/testing"], [path.join(root, "packages/b/src/testing.ts")], "a development-only subpath maps through its condition's types");
  put("packages/c/package.json", JSON.stringify({ name: "@x/c", exports: { "./*": { types: "./dist/*.d.ts" } } }));
  assert.throws(() => writeTscProject({ contentRoot: root, packageDir: path.join(root, "packages/a"), workspace: ["packages/c"], tmpdir: realpathTmp(t, "rk-tscproj-out-") }), /@x\/c exports \.\/\* with types \.\/dist\/\*\.d\.ts, and packages\/c\/src does not exist/);
  put("packages/d/package.json", JSON.stringify({ name: "@x/d", exports: { "./*/x": { types: "./dist/*/x.d.ts" } } })); put("packages/d/src/k.ts", "");
  assert.throws(() => writeTscProject({ contentRoot: root, packageDir: path.join(root, "packages/a"), workspace: ["packages/d"], tmpdir: realpathTmp(t, "rk-tscproj-out-") }), /only one trailing \* pattern maps to src/);
});

test("runner: a tsc row checks through the generated project, which exists while tsc runs and is gone after; a project that cannot be built fails the row by name", async (t) => {
  const root = realpathTmp(t, "rk-tscrun-");
  const put = (rel, body) => { mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); writeFileSync(path.join(root, rel), body); };
  put("packages/a/package.json", JSON.stringify({ name: "@x/a", dependencies: { "@x/b": "^1" } })); put("packages/a/tsconfig.json", "{}");
  put("packages/b/package.json", JSON.stringify({ name: "@x/b", exports: { ".": { types: "./dist/index.d.ts" } } })); put("packages/b/src/index.ts", "");
  const planned = planScans({ changed: ["packages/a/package.json"], contentRoot: root, liveRoot: root, platform: process.platform });
  const plan = { ...planned, scans: planned.scans.filter((s) => s.id === "tsc:a") };
  assert.deepEqual(plan.scans[0]?.args, ["exec", "tsc", "--noEmit", "-p", TSC_PROJECT], "planned from the real tree: a has a workspace sibling");
  const seen = [];
  const spawn = (command, args) => {
    if (args.length === 1 && /version/.test(args[0])) return { status: 0, stdout: "pnpm 11.25.0\n", stderr: "" };
    const project = args[args.indexOf("-p") + 1];
    seen.push({ project, existed: existsSync(project), config: existsSync(project) ? JSON.parse(readFileSync(project, "utf8")) : null });
    return { status: 0, stdout: "", stderr: "" };
  };
  const result = await runScans(plan, deps({ spawn, exists: existsSync, readFile: (p) => readFileSync(p, "utf8") }));
  const row = result.scans.find((s) => s.id === "tsc:a");
  assert.equal(row.status, "pass", JSON.stringify(row));
  assert.equal(seen.length, 1); assert.equal(seen[0].existed, true);
  assert.notEqual(seen[0].project, TSC_PROJECT);
  assert.deepEqual(seen[0].config.compilerOptions.paths, { "@x/b": [path.join(root, "packages/b/src/index.ts")] });
  assert.equal(existsSync(path.dirname(seen[0].project)), false, "the generated project is removed after the run");
  rmSync(path.join(root, "packages/b/src/index.ts"));
  const broken = await runScans(plan, deps({ spawn, exists: existsSync, readFile: (p) => readFileSync(p, "utf8") }));
  const bad = broken.scans.find((s) => s.id === "tsc:a");
  assert.equal(bad.status, "fail"); assert.equal(bad.code, "TSC_PROJECT"); assert.match(bad.detail, /has no committed source/);
  assert.equal(seen.length, 1, "tsc never ran against a sibling it could not map");
});

test("plan: JS packages select lockfile, audit, tsc and eslint when configured; unchanged areas select nothing", () => {
  const extra = { "packages/p/package.json": '{"license":"MIT","scripts":{"test":"x"}}', "packages/p/tsconfig.json": "{}", "packages/p/eslint.config.mjs": "" };
  const { plan } = planFor(["packages/p/package.json"], extra);
  assert.deepEqual(ids(plan, "A").filter((i) => i.startsWith("pnpm")), ["pnpm-lockfile", "pnpm-audit"]);
  // Typecheck and lint run as class A; project tests run after admission.
  assert.ok(ids(plan, "A").includes("tsc:p"));
  assert.ok(ids(plan, "A").includes("eslint:p"));
  assert.ok(ids(plan, "B").includes("test:npm:p"));
  const quiet = planFor(["README.md"], { "README.md": "x" }).plan;
  assert.equal(ids(quiet).filter((i) => /cargo|pnpm|clippy|tsc/.test(i)).length, 0);
});

test("plan: tests are omitted when includeTests is false; workflows select actionlint; swift is a note off macOS", () => {
  const { plan } = planFor(["crates/foo/src/lib.rs", ".github/workflows/ci.yml", "swift/a.swift"], { ".github/workflows/ci.yml": "a: b", "swift/a.swift": "", "Package.swift": "" }, { includeTests: false });
  assert.equal(ids(plan).filter((i) => i.startsWith("test:")).length, 0);
  assert.ok(ids(plan, "A").includes("actionlint"));
  assert.ok(ids(plan, "A").includes("yaml-parse"));
  assert.equal(plan.notes.length, 2);
  assert.ok(plan.notes.some((n) => /^swift-typecheck skipped/.test(n)));
  assert.ok(plan.notes.some((n) => /`swift build` is required on the Mac host/.test(n)));
  const mac = planFor(["swift/a.swift"], { "swift/a.swift": "", "Package.swift": "" }, { platform: "darwin" }).plan;
  assert.ok(ids(mac, "B").includes("swift-build"));
});

test("plan: swift build runs once per nearest Swift package, in its own directory (rightkit#1229)", () => {
  const files = { "swift/RightKitHub/Package.swift": "", "swift/RightKitHub/Sources/Hub/a.swift": "", "swift/RightKitHub/Sources/Hub/b.swift": "", "swift/Loose/c.swift": "" };
  const { plan } = planFor(Object.keys(files), files, { platform: "darwin" });
  const swift = plan.scans.filter((s) => s.tool === "swift");
  assert.deepEqual(swift.map((s) => [s.id, s.cwd, s.class]), [["swift-typecheck:swift/RightKitHub", "swift/RightKitHub", "B"], ["swift-build:swift/RightKitHub", "swift/RightKitHub", "B"]], "one type-check and one build of the nested package, none at the root");
  assert.ok(plan.notes.some((n) => /swift\/Loose\/c\.swift: no Package\.swift/.test(n)), "a file outside any package is named, not silently skipped");
});

test("plan: scanSetDigest is stable and changes with the scan set", () => {
  const a = planFor(["crates/foo/src/lib.rs"]).plan;
  const b = planFor(["crates/foo/src/lib.rs"]).plan;
  assert.equal(a.scanSetDigest, b.scanSetDigest);
  const c = planFor(["crates/foo/Cargo.toml"]).plan;
  assert.notEqual(a.scanSetDigest, c.scanSetDigest);
  assert.match(a.scanSetDigest, /^[0-9a-f]{64}$/);
  assert.equal(digestScanSet(a.scans), a.scanSetDigest);
  assert.equal(canonicalJson({ b: 1, a: [2, { d: 1, c: 2 }] }), '{"a":[2,{"c":2,"d":1}],"b":1}');
});

test("builders produce the exact command lines the CI gate and local publish use", () => {
  assert.deepEqual(clippyArgs("a", { features: ["--all-features"] }), ["clippy", "-p", "a", "--no-deps", "--all-targets", "--all-features", "--", "-D", "warnings"]);
  assert.deepEqual(clippyArgs(["a", "b"], { messageFormat: "json-render-diagnostics" }), ["clippy", "-p", "a", "-p", "b", "--message-format=json-render-diagnostics", "--no-deps", "--all-targets", "--", "-D", "warnings"]);
  assert.deepEqual(checkArgs("a", { features: ["--all-features"] }), ["check", "-p", "a", "--all-targets", "--all-features"]);
  assert.deepEqual(docArgs("a"), ["doc", "-p", "a", "--no-deps", "--all-features", "--locked"]);
  assert.deepEqual(fmtCheckArgs("a"), ["fmt", "-p", "a", "--check"]);
  assert.deepEqual(fmtCheckArgs(), ["fmt", "--all", "--check"]);
  assert.deepEqual(metadataArgs(), ["metadata", "--no-deps", "--format-version", "1", "--locked"]);
});

// A recording spawn: probes answer a version, every other call is logged and returns `status`.
function fakeSpawn({ missing = [], failing = [], log = [], shellcheckVersion = PINNED_SCAN_TOOLS.shellcheck } = {}) {
  return (command, args) => {
    log.push([command, ...args]);
    const name = path.basename(command).replace(/\.exe$/, "");
    if (missing.includes(name)) return { error: Object.assign(new Error(`spawn ${name} ENOENT`), { code: "ENOENT" }), status: null };
    const isProbe = args.length === 1 && args[0].includes("version") || (args.length === 2 && args[0] === "cargo" && args[1] === "--version") || (args.length === 2 && args[0] === "audit" && args[1] === "--version");
    // ShellCheck answers as the real one does (a banner, then its version), at the version class A accepts.
    if (isProbe && name === "shellcheck") return { status: 0, stdout: `ShellCheck - shell script analysis tool\nversion: ${shellcheckVersion}\nlicense: GNU General Public License, version 3\n`, stderr: "" };
    if (isProbe) return { status: 0, stdout: `${name} 1.0.0\n`, stderr: "" };
    if (failing.some((f) => args.join(" ").includes(f))) return { status: 1, stdout: "", stderr: "boom\n" };
    // A test run prints its runner's summary, as node:test does; class A test scans record those counts as evidence.
    if (args.includes("test") || args.includes("--test")) return { status: 0, stdout: TEST_SUMMARY, stderr: "" };
    return { status: 0, stdout: "", stderr: "" };
  };
}
const TEST_SUMMARY = "ℹ tests 3\nℹ pass 3\nℹ fail 0\nℹ skipped 0\n";
// RA-18: every scan analyzer runs from an enrolled executable (the scan-tool policy), never from PATH. The enrolment is a described tree: an absolute
// path, the digest of its bytes and the version its probe answers, judged by the module's own resolver over `toolOps` (the tests of the judging itself
// are the "[RA-18]" tests below); no analyzer is faked beyond what fakeSpawn already stands in for.
const toolBytesDigest = (tool) => crypto.createHash("sha256").update(`${tool} enrolled bytes`).digest("hex");
const enrolledTool = (tool, version = tool === "shellcheck" ? PINNED_SCAN_TOOLS.shellcheck : "1.0.0") => ({ path: `/opt/rk-tools/${tool}/${tool}`, sha256: toolBytesDigest(tool), version });
const TOOL_POLICY = Object.freeze(Object.fromEntries(["actionlint", "shellcheck", "cargo-deny", "cargo-audit"].map((tool) => [tool, enrolledTool(tool)])));
const toolOps = (bytes = {}) => ({ realpath: (p) => p, stat: () => ({ isFile: () => true, mode: 0o755 }), digestFile: (p) => bytes[p] ?? toolBytesDigest(path.posix.basename(p)) });
const deps = (over = {}) => ({ toolPolicy: TOOL_POLICY, toolOps: toolOps(), spawn: fakeSpawn(), ...fakeFs({}), findRustfmt: () => "rustfmt", loadToml: async () => () => ({}), scanSecrets: async () => () => [], env: {}, execPath: "node", ensureAdvisoryDb: () => "/cache/advisory-db/pinned", prepareDenyOverlay: () => ({ configPath: "/tmp/rk-deny/deny.toml", cleanup() {} }), ...over });

test("runner: all scans pass and the result is a plain receipt-ready object", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const result = await runScans(plan, deps({ ...fs }));
  assert.equal(result.ok, true, JSON.stringify(scanFailures(result)));
  assert.deepEqual(JSON.parse(JSON.stringify(result)), result);
  assert.equal(result.scanSetDigest, plan.scanSetDigest);
  assert.ok(result.toolVersions.rustright);
  assert.ok(result.scans.every((s) => s.status === "pass"));
  const order = result.scans.map((s) => s.class).join("");
  assert.match(order, /^A+B+$/, "class A runs before class B");
});

test("runner: the rustright version recorded for the cache is cargo's, so a toolchain upgrade invalidates cached passes", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const log = [];
  await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }) }));
  const probes = log.filter(([command]) => command === "rustright" || command === "cargo").filter((call) => call.includes("--version"));
  assert.deepEqual(probes, [["rustright", "cargo", "--version"]], "`rustright --version` would record the client, not the toolchain");
});

test("runner: a missing required tool FAILS, never skips", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const result = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ missing: ["rustright"] }) }));
  assert.equal(result.ok, false);
  const metadata = result.scans.find((s) => s.id === "cargo-metadata");
  assert.equal(metadata.status, "fail");
  assert.equal(metadata.code, "TOOL_MISSING");
  assert.match(metadata.detail, /never skipped/);
  assert.equal(result.toolVersions.rustright, null);
  assert.ok(!result.scans.some((s) => s.status === "skipped"));
});

test("runner: missing rustfmt and missing TOML parser fail", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const result = await runScans(plan, deps({ ...fs, findRustfmt: () => null, loadToml: async () => { throw new Error("nope"); } }));
  assert.equal(result.scans.find((s) => s.id === "rustfmt:2024").code, "TOOL_MISSING");
  assert.equal(result.scans.find((s) => s.id === "toml-parse").code, "TOOL_MISSING");
});

// publish.yml run 40286333676 (verify, macOS + Windows): the gate runs 4 jobs, so `spawn` is async, and a host whose rustup has only
// `stable-*` toolchains reaches findRustfmt's `which` fallback, which got a Promise (no status) and called rustfmt missing.
test("runner: concurrent scans still find rustfmt through `which` on a host with only stable-* toolchains", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const sync = fakeSpawn();
  const lookups = [];
  const lookupSpawn = (command, args) => { lookups.push([command, ...args]); return { status: 0, stdout: "/home/u/.cargo/bin/rustfmt\n", stderr: "" }; };
  const over = { ...fs, findRustfmt: scansModule.findRustfmt, readdir: () => ["stable-x86_64-unknown-linux-gnu"], platform: "linux", spawn: async (c, a) => sync(c, a), jobs: 4 };
  const result = await runScans(plan, deps({ ...over, lookupSpawn }));
  const row = result.scans.find((s) => s.id === "rustfmt:2024");
  assert.equal(row.status, "pass", JSON.stringify(row));
  assert.ok(lookups.length > 0);
  for (const lookup of lookups) assert.deepEqual(lookup, ["which", "rustfmt"]);
  // Original: the async spawn answered the lookup.
  const red = await runScans(plan, deps({ ...over, lookupSpawn: over.spawn }));
  assert.equal(red.scans.find((s) => s.id === "rustfmt:2024").status, "fail");
});

test("findRustfmt refuses an async spawn rather than reporting rustfmt missing", () => {
  assert.throws(() => scansModule.findRustfmt({ env: {}, exists: () => false, platform: "linux", spawn: async () => ({ status: 0, stdout: "/x/rustfmt\n" }) }), /synchronous spawn/);
});

test("runner: a failed class A scan leaves class B not-run", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const log = [];
  const result = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ failing: ["deny --frozen"], log }) }));
  assert.equal(result.scans.find((s) => s.id === "cargo-deny").status, "fail");
  const b = result.scans.filter((s) => s.class === "B");
  assert.ok(b.length > 0 && b.every((s) => s.status === "not-run"));
  assert.ok(!log.some((c) => c.includes("clippy")), "no compiler command ran");
  assert.equal(result.ok, false);
  assert.ok(scanFailures(result).some((l) => l.startsWith("cargo-deny")));
});

test("runner: classes [A] runs no class B; exclude is an explicit omission", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const onlyA = await runScans(plan, deps({ ...fs, classes: ["A"] }));
  assert.ok(onlyA.scans.every((s) => s.class === "A"));
  assert.notEqual(onlyA.scanSetDigest, plan.scanSetDigest);
  assert.equal(onlyA.scanSetDigest, plan.classDigests.A);
  const noTests = await runScans(plan, deps({ ...fs, exclude: (s) => s.id.startsWith("test:") }));
  assert.ok(!noTests.scans.some((s) => s.id.startsWith("test:")));
});

test("runner: Rust scans run in the live root with rustdoc warnings as errors; content scans in the content root", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml", "x.mjs"], { "x.mjs": "" });
  const calls = [];
  const spawn = (command, args, options) => { calls.push({ command, args, options }); return fakeSpawn()(command, args); };
  await runScans(plan, deps({ ...fs, spawn }));
  const doc = calls.find((c) => c.args.includes("doc"));
  assert.equal(doc.options.env.RUSTDOCFLAGS, "-D warnings");
  assert.equal(path.normalize(doc.options.cwd), path.normalize(LIVE));
  const nodeCheck = calls.find((c) => c.args[0] === "--check" && c.args[1] === "x.mjs");
  assert.equal(path.normalize(nodeCheck.options.cwd), path.normalize(CONTENT));
});

test("internal checks: JSON, changelog heading, license, ownership catalog and secret scan report problems", async () => {
  const files = {
    "bad.json": "{", "ok.json": "{}",
    "crates/foo/Cargo.toml": 'version = "2.0.0"\n', "crates/foo/CHANGELOG.md": "## 1.9.0\n", "crates/foo/src/lib.rs": "",
    "packages/release/rightkit-ownership.json": "a", "crates/rightkit-ownership/catalog/ownership-catalog.json": "b",
    "packages/q/package.json": '{"name":"q"}',
  };
  const fs = fakeFs(files, files);
  const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32", includeTests: false });
  const result = await runScans(plan, { ...deps({ ...fs }), classes: ["A"], scanSecrets: async () => () => ["crates/foo/.env"] });
  const by = (id) => result.scans.find((s) => s.id === id);
  assert.match(by("json-parse").detail, /bad\.json/);
  assert.match(by("changelog-version:foo").detail, /2\.0\.0/);
  assert.match(by("license").detail, /crates\/foo\/Cargo\.toml/);
  assert.match(by("license").detail, /packages\/q\/package\.json/);
  assert.equal(by("ownership-catalog").status, "fail");
  assert.match(by("secret-scan").detail, /\.env/);
});

test("license: a crate that can never be published needs no license key; the secret scan runs in the repository-gate mode", async () => {
  const crate = (name, tail) => ({ [`crates/${name}/Cargo.toml`]: `[package]\nname = "${name}"\nversion = "1.0.0"\n${tail}`, [`crates/${name}/src/lib.rs`]: "" });
  const files = {
    ...crate("nopub", "publish = false\n"),
    ...crate("emptypub", "publish = [ ]\n"),
    ...crate("metapub", "\n[package.metadata.x]\npublish = false\n"),
    ...crate("binpub", "\n[[bin]]\nname = \"b\"\npublish = false\n"),
    ...crate("arraymetapub", "\n[[package.metadata.x]]\npublish = false\n"),
    ...crate("pkgthenbin", "publish = false\n[[bin]]\nname = \"b\"\n"),
    ...crate("truepub", "publish = true\n"),
  };
  const fs = fakeFs(files, files);
  const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", includeTests: false });
  const options = [];
  const result = await runScans(plan, { ...deps({ ...fs }), classes: ["A"], scanSecrets: async () => (dir, opts) => { options.push(opts); return []; } });
  const license = result.scans.find((s) => s.id === "license");
  assert.match(license.detail, /crates\/metapub\/Cargo\.toml/, "publish = false outside [package] does not exempt");
  assert.match(license.detail, /crates\/binpub\/Cargo\.toml/, "publish = false under [[bin]] does not exempt");
  assert.match(license.detail, /crates\/arraymetapub\/Cargo\.toml/, "publish = false under [[package.metadata.x]] does not exempt");
  assert.doesNotMatch(license.detail, /pkgthenbin/, "publish = false in [package] before a [[bin]] still exempts");
  assert.match(license.detail, /crates\/truepub\/Cargo\.toml/);
  assert.doesNotMatch(license.detail, /nopub|emptypub/);
  assert.ok(options.length > 0 && options.every((o) => o?.envTemplates === true && o.repoRoot === CONTENT), "the repository scan runs in the repository-gate mode, against the gated commit's records");
});

test("secret-scan: a violation found through two overlapping units is reported once, as the scanner names it", async () => {
  const files = {
    "crates/foo/Cargo.toml": '[package]\nname = "foo"\nversion = "1.0.0"\nlicense = "MIT"\n', "crates/foo/src/lib.rs": "",
    "packages/foo/package.json": '{"name":"foo","private":true}',
  };
  const fs = fakeFs(files, files);
  const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", includeTests: false });
  const dirs = [];
  const scanSecrets = async () => (dir, opts) => { dirs.push(dir); return [".env.example: env template (sha256 abc) is not recorded", "docs/vec.md:3: content matches a GitHub token (gh*_) (line 3)"]; };
  const result = await runScans(plan, { ...deps({ ...fs }), classes: ["A"], scanSecrets });
  const secret = result.scans.find((s) => s.id === "secret-scan");
  assert.equal(secret.status, "fail");
  assert.deepEqual(dirs, [path.join(CONTENT, ".")], "the whole tree is scanned, once");
  assert.equal(secret.detail, ".env.example: env template (sha256 abc) is not recorded; docs/vec.md:3: content matches a GitHub token (gh*_) (line 3)");
});

test("secret-scan: the gate admits an env template and a fixture only by the records of the gated commit", async (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-gate-secret-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sha = (text) => crypto.createHash("sha256").update(text).digest("hex");
  const template = "API_URL=http://localhost:3000\nPOSTGRES_PASSWORD=postgres\n";
  const vector = `// fake test vector\nlet t = "${"gh" + "p_" + "A".repeat(24)}";\n`;
  const put = (name, body) => { mkdirSync(path.dirname(path.join(root, name)), { recursive: true }); writeFileSync(path.join(root, name), body); };
  put("package.json", '{"name":"app","private":true}');
  put(".env.example", template);
  put("src/redact.rs", vector);
  const run = async () => {
    const plan = planScans({ changed: [".env.example", "src/redact.rs"], contentRoot: root, liveRoot: root, platform: "linux", includeTests: false, npmUnits: [{ name: "app", dir: "." }] });
    const result = await runScans(plan, { classes: ["A"], exclude: (scan) => scan.id !== "secret-scan" });
    return result.scans.find((s) => s.id === "secret-scan");
  };
  const refused = await run();
  assert.equal(refused.status, "fail");
  assert.match(refused.detail, new RegExp(`\\.env\\.example: env template \\(sha256 ${sha(template)}\\) is not recorded in \\.rightkit/secret-scan-records\\.json; after reviewing`));
  assert.match(refused.detail, new RegExp(`src/redact\\.rs:2: content matches a GitHub token \\(gh\\*_\\) \\(line 2\\); sha256 ${sha(vector)}`));
  put(".rightkit/secret-scan-records.json", JSON.stringify({ schema: 1, records: [
    { path: ".env.example", sha256: sha(template), kind: "env-template", note: "local dev defaults only" },
    { path: "src/redact.rs", sha256: sha(vector), kind: "fixture", note: "redaction test vector, fake value" },
  ] }));
  const admitted = await run();
  assert.equal(admitted.status, "pass", admitted.detail);
  put(".env.example", `${template}EXTRA=1\n`);
  assert.match((await run()).detail, /\.env\.example: env template changed since it was recorded/);
});

test("no local compile grant: every broker scan is deferred by name, never passed and never run outside the broker", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], {}, { localCompile: false });
  const broker = ["cargo-metadata", "cargo-deny", "cargo-audit", "cargo-package-list:foo", "clippy:foo", "doc:foo", "test:rust:foo"];
  assert.deepEqual([...plan.deferred].sort(), [...broker].sort());
  for (const id of broker) assert.ok(plan.scans.find((x) => x.id === id)?.deferred, `${id} stays in the plan, deferred`);
  const log = [];
  const result = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }) }));
  assert.equal(result.ok, false, "a deferred scan is not a pass");
  assert.equal(result.complete, false);
  const classA = ["cargo-metadata", "cargo-deny", "cargo-audit", "cargo-package-list:foo"];
  for (const id of classA) assert.equal(result.scans.find((s) => s.id === id).status, "deferred");
  // A deferred class A scan is not a class A pass: no class B scan runs after it.
  for (const s of result.scans.filter((x) => x.class === "B")) assert.equal(s.status, "not-run", s.id);
  assert.ok(!log.some((c) => /\bcargo\b/.test(c)), "no cargo runs outside the broker");
  const lines = scanDeferrals(result);
  assert.equal(lines.length, classA.length);
  for (const id of classA) assert.ok(lines.some((l) => l.startsWith(`${id}: deferred, not passed`)));
  assert.ok(plan.notes.some((n) => /deferred, not passed/.test(n) && n.includes("clippy:foo")));
  // With a grant nothing is deferred.
  assert.deepEqual(planFor(["crates/foo/Cargo.toml"]).plan.deferred, []);
});

test("a workspace Cargo.lock or toolchain change puts every crate in scope", () => {
  for (const changed of [["Cargo.lock"], ["Cargo.toml"], ["rust-toolchain.toml"], [".cargo/config.toml"]]) {
    const extra = { "Cargo.lock": "version = 4\n", "Cargo.toml": "[workspace]\n", "rust-toolchain.toml": "[toolchain]\n", ".cargo/config.toml": "[build]\n", "crates/bar/Cargo.toml": crateFiles["crates/foo/Cargo.toml"], "crates/bar/src/lib.rs": "pub fn g() {}\n" };
    const { plan } = planFor(changed, extra, { listDir: () => ["foo", "bar"] });
    for (const name of ["foo", "bar"]) {
      for (const kind of ["clippy", "doc", "test:rust"]) {
        assert.ok(plan.scans.some((s) => s.id === `${kind}:${name}`), `${changed[0]} plans ${kind}:${name}`);
      }
    }
  }
});

test("content scans run on the exported commit; generated-docs (repository code, no compile) is class A", () => {
  const extra = { ".github/workflows/ci.yml": "a: b", "scripts/generate-index.mjs": "", "packages/p/package.json": '{"license":"MIT"}' };
  const { plan } = planFor([".github/workflows/ci.yml", "packages/p/package.json"], extra);
  const by = (id) => plan.scans.find((s) => s.id === id);
  assert.equal(by("actionlint").root, "content");
  assert.equal(by("pnpm-lockfile").root, "content");
  assert.equal(by("pnpm-audit").root, "content");
  assert.equal(by("generated-docs").class, "A");
  assert.equal(scanClassOf("generated-docs"), "A");
  // Every class A scan is content-rooted or an internal check, except those that execute the repository's code (tests, typecheck,
  // lint, generated docs): they read the live checkout, which the gate verifies equals the commit, and `check` never runs them.
  const live = plan.scans.filter((s) => s.class === "A" && !s.internal && s.root === "live");
  assert.deepEqual(live.filter((s) => s.executes !== true).map((s) => s.id), []);
  assert.deepEqual(live.map((s) => s.id), ["generated-docs"]);
});

test("plan: a crate directory name with shell metacharacters becomes a failing path-policy scan", () => {
  const evil = "crates/a&echo/Cargo.toml";
  const fs = fakeFs({ [evil]: "" }, {});
  const plan = planScans({ changed: [evil], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32" });
  const refused = plan.scans.find((s) => s.id.startsWith("path-policy:"));
  assert.match(refused.detail, /not a plain name/);
  assert.ok(!plan.scans.some((s) => s.args?.some((a) => a.includes("a&echo") && s.tool !== "rustfmt")));
});

test("spawn never uses a shell: Windows shims accept only allowlisted arguments", async () => {
  const env = { Path: "C:\\bin;C:\\tools", PATHEXT: ".COM;.EXE;.BAT;.CMD", ComSpec: "C:\\Windows\\System32\\cmd.exe" };
  const present = new Set(["C:\\bin\\pnpm.cmd", "C:\\tools\\rustright.exe", "C:\\tools\\rustright.cmd", "C:\\bin\\other.cmd"].map((p) => path.win32.normalize(p)));
  const exists = (p) => present.has(path.win32.normalize(p));
  const inv = (command, args, over = {}) => resolveInvocation(command, args, { platform: "win32", env, exists, execPath: "node.exe", ...over });
  // .exe is preferred over .cmd and started directly, with the argument as one argv element.
  const exe = inv("rustright", ["cargo", "metadata", "& echo X"]);
  assert.match(exe.file, /rustright\.exe$/i);
  assert.deepEqual(exe.args, ["cargo", "metadata", "& echo X"]);
  assert.equal(exe.verbatim, false);
  // A .cmd shim never receives a shell metacharacter.
  for (const evil of ["& echo X", "--version & echo X", "a|b", "a>b", "%PATH%", "a^b", "\"x\"", "x y", "a;b", "$(x)"]) {
    const r = inv("other", [evil]);
    assert.ok(r.error, `rejects ${JSON.stringify(evil)}`);
    assert.match(r.error.message, /refusing/);
  }
  const ok = inv("other", ["install", "--frozen-lockfile", "packages/a.test.mjs"]);
  assert.equal(ok.verbatim, true);
  assert.match(ok.args.at(-1), /^""C:\\bin\\other\.cmd" install --frozen-lockfile packages\/a\.test\.mjs"$/);
  // A missing command is ENOENT, and the current directory is never searched.
  assert.equal(inv("nothing", []).error.code, "ENOENT");
  // npm-style pnpm.cmd runs through node, so even odd arguments stay argv elements.
  present.add(path.win32.normalize("C:\\bin\\node_modules\\pnpm\\bin\\pnpm.cjs"));
  const pnpm = inv("pnpm", ["audit", "& echo X"]);
  assert.equal(pnpm.file, "node.exe");
  assert.deepEqual(pnpm.args.slice(1), ["audit", "& echo X"]);
  // POSIX passes argv through untouched.
  assert.deepEqual(resolveInvocation("x", ["& echo X"], { platform: "linux" }), { file: "x", args: ["& echo X"], verbatim: false });
  // Real spawn: an argument with `& echo` is data, not a command (a shell would print RK_INJECTED on its own line).
  const r = defaultSpawn(process.execPath, ["-e", "console.log(JSON.stringify(process.argv.slice(1)))", "--", "--version & echo RK_INJECTED"], { env: process.env });
  assert.equal(r.status, 0);
  assert.deepEqual(r.stdout.trim().split(/\r?\n/), [JSON.stringify(["--version & echo RK_INJECTED"])]);});

test("a thrown scan error is a failure, not a pass", async () => {
  const { fs, plan } = planFor(["a.json"], { "a.json": "{}" });
  const result = await runScans(plan, deps({ readFile: () => { throw new Error("disk"); }, exists: fs.exists, classes: ["A"] }));
  assert.equal(result.ok, false);
  assert.equal(result.scans[0].status, "fail");
  assert.match(result.scans[0].detail, /disk/);
});

// ---- security: path containment, shell-shim arguments, class order, trusted code ----------------------------

test("plan: absolute or escaping changed paths become failing path-policy scans and are never run", async () => {
  const files = { "x.mjs": "", "a.json": "{}" };
  const fs = fakeFs(files, files);
  const bad = ["../outside.mjs", "a/../../outside.mjs", "/etc/passwd.mjs", "C:/Windows/x.mjs", "C:\\Windows\\y.mjs", "\\\\host\\share\\z.mjs", "..", "x\0.mjs"];
  const plan = planScans({ changed: ["x.mjs", "a.json", ...bad], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32", includeTests: false });
  const policy = plan.scans.filter((s) => s.id.startsWith("path-policy:"));
  assert.equal(policy.length, bad.length);
  assert.ok(policy.every((s) => s.class === "A" && scanClassOf(s.id) === "A"));
  assert.deepEqual(plan.scans.filter((s) => s.id.startsWith("node-check:")).map((s) => s.id), ["node-check:x.mjs"]);
  const log = [];
  const result = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }), classes: ["A"] }));
  assert.equal(result.ok, false);
  assert.equal(result.scans.filter((s) => s.id.startsWith("path-policy:")).every((s) => s.status === "fail" && /refused, never run/.test(s.detail)), true);
  assert.ok(!log.some((c) => c.some((a) => /outside|passwd|Windows|share/.test(a))), "a refused path reaches no spawn");
  assert.ok(scanFailures(result).length >= bad.length);
});

test("plan: a crate or package directory name with a shell metacharacter is refused and never spawned", async () => {
  for (const name of ["a&b", "a|b", "a^b", "a%b", 'a"b', "a b", "a'b", "a;b", "a`b", "a$b", "a(b"]) {
    const files = { [`crates/${name}/Cargo.toml`]: 'version = "1.0.0"\nlicense = "MIT"\n', [`crates/${name}/src/lib.rs`]: "", [`packages/${name}/package.json`]: '{"license":"MIT","scripts":{"test":"x"}}' };
    const fs = fakeFs(files, files);
    const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32" });
    assert.ok(plan.scans.some((s) => s.id.startsWith("path-policy:")), `${name} is refused`);
    for (const s of plan.scans.filter((x) => x.tool === "rustright" || x.tool === "pnpm" || x.tool === "cargo")) {
      assert.ok(!s.args.some((a) => a.includes(name)), `${name} reaches no shell-routed argv (${s.id})`);
    }
    const log = [];
    await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }) }));
    const shellRouted = log.filter((c) => ["rustright", "pnpm", "cargo"].includes(path.basename(c[0])));
    assert.ok(!shellRouted.some((c) => c.slice(1).some((a) => a.includes(name))), `${name} never spawned through rightkit or pnpm`);
  }
});

test("resolveInvocation: a Node cmd-shim (npm, pnpm's global shim) runs as node + its JS entry, no shell, any argument (rightkit#1261)", () => {
  const files = {
    // nvm's npm.cmd as installed on the Dell (2026-10-29): npm-prefix.js comes first and is not the entry.
    "C:\\nvm\\npm.cmd": ':: Created by npm, please don\'t edit manually.\r\n@ECHO OFF\r\n\r\nSETLOCAL\r\n\r\nSET "NODE_EXE=%~dp0\\node.exe"\r\nIF NOT EXIST "%NODE_EXE%" (\r\n  SET "NODE_EXE=node"\r\n)\r\n\r\nSET "NPM_PREFIX_JS=%~dp0\\node_modules\\npm\\bin\\npm-prefix.js"\r\nSET "NPM_CLI_JS=%~dp0\\node_modules\\npm\\bin\\npm-cli.js"\r\nFOR /F "delims=" %%F IN (\'CALL "%NODE_EXE%" "%NPM_PREFIX_JS%"\') DO (\r\n  SET "NPM_PREFIX_NPM_CLI_JS=%%F\\node_modules\\npm\\bin\\npm-cli.js"\r\n)\r\nIF EXIST "%NPM_PREFIX_NPM_CLI_JS%" (\r\n  SET "NPM_CLI_JS=%NPM_PREFIX_NPM_CLI_JS%"\r\n)\r\n\r\n"%NODE_EXE%" "%NPM_CLI_JS%" %*\r\n',
    "C:\\nvm\\node_modules\\npm\\bin\\npm-cli.js": "",
    "C:\\nvm\\node_modules\\npm\\bin\\npm-prefix.js": "",
    "C:\\pnpm\\bin\\pnpm.CMD": '@SETLOCAL\r\n@IF EXIST "%~dp0\\node.exe" (\r\n  "%~dp0\\node.exe"  "%~dp0\\..\\global\\v11\\abc\\node_modules\\pnpm\\bin\\pnpm.mjs" %*\r\n) ELSE (\r\n  node  "%~dp0\\..\\global\\v11\\abc\\node_modules\\pnpm\\bin\\pnpm.mjs" %*\r\n)\r\n',
    "C:\\pnpm\\global\\v11\\abc\\node_modules\\pnpm\\bin\\pnpm.mjs": "",
    "C:\\tools\\odd.cmd": "@echo off\r\nsomething.exe %*\r\n",
  };
  // Windows file names are case-insensitive (the shim is pnpm.CMD; the lookup tries .cmd).
  const byLower = new Map(Object.entries(files).map(([k, v]) => [k.toLowerCase(), v]));
  const exists = (f) => byLower.has(f.toLowerCase());
  const readFile = (f) => { if (!exists(f)) throw new Error("ENOENT"); return byLower.get(f.toLowerCase()); };
  const env = { PATH: "C:\\nvm;C:\\pnpm\\bin;C:\\tools", PATHEXT: ".COM;.EXE;.BAT;.CMD" };
  const inv = (command, args) => resolveInvocation(command, args, { platform: "win32", env, exists, readFile, execPath: "node.exe" });
  assert.deepEqual(inv("npm", ["pack", "--pack-destination", "D:\\a b\\out", "x&y"]), { file: "node.exe", args: ["C:\\nvm\\node_modules\\npm\\bin\\npm-cli.js", "pack", "--pack-destination", "D:\\a b\\out", "x&y"], verbatim: false });
  assert.deepEqual(inv("pnpm", ["install", "--offline"]), { file: "node.exe", args: ["C:\\pnpm\\global\\v11\\abc\\node_modules\\pnpm\\bin\\pnpm.mjs", "install", "--offline"], verbatim: false });
  // A .cmd that names no Node entry keeps the strict shell path.
  assert.equal(inv("odd", ["a"]).file, "cmd.exe");
  assert.match(inv("odd", ["a b"]).error.message, /refusing to pass/);
});

test("resolveInvocation: Windows .cmd shims take only strictly plain arguments; anything else is refused, not escaped", () => {
  const exists = (p) => ["C:\\bin\\rustright.cmd", "C:\\bin\\pnpm.cmd", "C:\\bin\\tool.exe"].includes(p);
  const env = { Path: "C:\\bin", PATHEXT: ".EXE;.CMD", ComSpec: "C:\\Windows\\System32\\cmd.exe" };
  const inv = (command, args) => resolveInvocation(command, args, { platform: "win32", env, exists, execPath: "node.exe" });
  for (const bad of ["a&b", "a|b", "a^b", "a%b", 'a"b', "a b", "a>b", "a<b", "a;b", "a`b", "a$b", "a(b", "a!b", "*", "a\nb"]) {
    const r = inv("rustright", ["cargo", `crates/${bad}`]);
    assert.ok(r.error, `${JSON.stringify(bad)} refused`);
    assert.match(r.error.message, /refusing/);
    assert.equal(r.file, undefined);
  }
  const ok = inv("rustright", ["cargo", "metadata", "--format-version", "1", "-p", "rightkit-fs", "crates/foo/Cargo.toml"]);
  assert.equal(ok.error, undefined);
  assert.equal(ok.verbatim, true);
  assert.equal(ok.file, "C:\\Windows\\System32\\cmd.exe");
  assert.deepEqual(ok.args.slice(0, 3), ["/d", "/s", "/c"]);
  assert.equal(ok.args[3], '""C:\\bin\\rustright.cmd" cargo metadata --format-version 1 -p rightkit-fs crates/foo/Cargo.toml"');
  // A real executable is never routed through cmd.exe, so its arguments are not shell-parsed.
  assert.deepEqual(inv("tool", ["a&b"]), { file: "C:\\bin\\tool.exe", args: ["a&b"], verbatim: false });
  // A shim whose own path is unsafe is refused.
  assert.ok(resolveInvocation("rustright", ["cargo"], { platform: "win32", env: { Path: "C:\\b&d" }, exists: (p) => p === "C:\\b&d\\rustright.cmd", execPath: "node.exe" }).error);
  // POSIX passes arguments through untouched (spawned without a shell).
  assert.deepEqual(resolveInvocation("rustright", ["cargo", "a&b"], { platform: "linux" }), { file: "rustright", args: ["cargo", "a&b"], verbatim: false });
});

test("runner: classAEarlier (the door's compile pass after its once-only class A, rightkit#1328) lets class B run alone; only the caller's explicit option does", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const log = [];
  const early = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }), classes: ["B"], classAEarlier: true }));
  assert.ok(early.scans.length > 0 && early.scans.every((s) => s.class === "B" && s.code !== "CLASS_A_REQUIRED"), "class B was not refused");
  assert.ok(early.scans.every((s) => s.class !== "A"), "no class A row ran in this pass");
  const truthy = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }), classes: ["B"], classAEarlier: "yes" }));
  assert.ok(truthy.scans.every((s) => s.code === "CLASS_A_REQUIRED"), "only `true` counts");
});

test("runner: class B alone is refused without valid class A evidence, and runs with it", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const log = [];
  const alone = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }), classes: ["B"] }));
  assert.equal(alone.ok, false);
  assert.ok(alone.scans.length > 0 && alone.scans.every((s) => s.class === "B" && s.status === "not-run" && s.code === "CLASS_A_REQUIRED"));
  assert.ok(!log.some((c) => c.includes("clippy")), "no class B command ran");
  // Evidence from a real class A run of the same scan set unlocks class B.
  const a = await runScans(plan, deps({ ...fs, classes: ["A"] }));
  assert.equal(a.ok, true);
  const withEvidence = await runScans(plan, deps({ ...fs, classes: ["B"], priorClassA: a }));
  assert.ok(withEvidence.scans.length > 0 && withEvidence.scans.every((s) => s.status === "pass"), JSON.stringify(scanFailures(withEvidence)));
  // Forged, failed, foreign or mismatched evidence is refused.
  const refused = async (prior) => (await runScans(plan, deps({ ...fs, classes: ["B"], priorClassA: prior }))).scans.every((s) => s.code === "CLASS_A_REQUIRED");
  assert.equal(await refused({ ...a, scans: a.scans.map((s) => ({ ...s, status: "fail" })) }), true);
  assert.equal(await refused({ ...a, classDigests: { ...a.classDigests, A: "0".repeat(64) } }), true);
  assert.equal(await refused({ ...a, scans: a.scans.slice(1) }), true);
  assert.equal(await refused({ ...a, schema: "other/1" }), true);
  // Evidence produced by another checker never unlocks class B: another version, the same version with other bytes (the
  // identity carries a content digest), or no/unknown identity. The identity is name@version#digest, never a bare version.
  assert.match(CHECKER_IDENTITY, /^checker#[0-9a-f]{16}$/);
  // The identity is a hash over the checker's own files: other bytes in one of them give another identity.
  const identityOver = (changed) => {
    const hash = crypto.createHash("sha256");
    for (const file of CHECKER_CLOSURE_FILES) { hash.update(file); hash.update("\0"); hash.update(readFileSync(new URL(file, import.meta.url))); if (file === changed) hash.update("\n"); hash.update("\0"); }
    return checkerIdentityOf("checker", hash.digest("hex"));
  };
  assert.equal(identityOver(), CHECKER_IDENTITY);
  assert.notEqual(identityOver("./deterministic-scans.mjs"), CHECKER_IDENTITY);
  assert.equal(a.checker, CHECKER_IDENTITY);
  assert.equal(await refused({ ...a, checker: "@rightkit/release@0.0.0#0000000000000000" }), true);
  assert.equal(await refused({ ...a, checker: `${CHECKER_IDENTITY.split("#")[0]}#${"f".repeat(16)}` }), true, "same version, changed checker bytes");
  assert.equal(await refused({ ...a, checker: CHECKER_IDENTITY.split("#")[0] }), true, "version-only identity");
  assert.equal(await refused({ ...a, checker: undefined }), true);
  assert.equal(await refused({ ...a, checker: null }), true);
  // C-1 on the real runner: the evidence rows must be exactly the plan's class A set — a duplicate row, an unknown rule row,
  // or a missing row is refused, and excluding even one class A scan in this call never unlocks class B.
  assert.equal(await refused({ ...a, scans: [...a.scans, a.scans[0]] }), true, "duplicate row");
  assert.equal(await refused({ ...a, scans: [...a.scans, { ...a.scans[0], id: "unknown-rule", command: "internal:unknown" }] }), true, "unknown rule row");
  assert.equal(await refused({ ...a, scans: a.scans.filter((_, i) => i !== 0) }), true, "missing row");
  const oneExcluded = await runScans(plan, deps({ ...fs, exclude: (s) => s.id === plan.scans.find((x) => x.class === "A").id }));
  assert.ok(oneExcluded.scans.filter((s) => s.class === "B").length > 0 && oneExcluded.scans.filter((s) => s.class === "B").every((s) => s.code === "CLASS_A_REQUIRED"), "one excluded class A scan blocks class B");
  const other = planFor(["crates/foo/Cargo.toml"]).plan;
  assert.notEqual(other.classDigests.A, plan.classDigests.A);
  assert.equal((await runScans(other, deps({ ...fakeFs(crateFiles, crateFiles), classes: ["B"], priorClassA: a }))).scans.every((s) => s.code === "CLASS_A_REQUIRED"), true);
});

test("plan: cargoCommand selects the cargo prefix (rustright cargo locally, plain cargo in CI)", () => {
  const ci = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], {}, { cargoCommand: ["cargo"] }).plan;
  const cargoScans = ci.scans.filter((s) => s.tool === "cargo");
  assert.ok(["cargo-metadata", "cargo-deny", "cargo-audit", "clippy:foo"].every((id) => cargoScans.some((s) => s.id === id)));
  assert.ok(cargoScans.every((s) => s.args[0] !== "cargo"));
  const PIN = "21d909e4c8bd4e14c7aea58bf980c881a0053ab1";
  assert.equal(cargoScans.find((s) => s.id === "cargo-deny").command, `RK_ADVISORY_DB_COMMIT=${PIN} cargo deny --frozen --metadata-path {advisoryMetadata} --config {advisoryDenyConfig} check`);
  assert.equal(cargoScans.find((s) => s.id === "cargo-audit").command, `RK_ADVISORY_DB_COMMIT=${PIN} cargo audit --db {advisoryDb} --no-fetch`);
  assert.ok(!ci.scans.some((s) => s.tool === "rustright"));
  assert.throws(() => planFor(["README.md"], { "README.md": "x" }, { cargoCommand: ["sh", "-c"] }), /cargoCommand/);
});

test("plan: the docs generator runs only from the trusted checkout, with the content root as data", async () => {
  const trusted = { "scripts/generate-index.mjs": "" };
  const fs = fakeFs({ ...trusted, "a.json": "{}" }, trusted);
  const plan = planScans({ changed: ["a.json", "scripts/generate-index.mjs"], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32", includeTests: false });
  const docs = plan.scans.find((s) => s.id === "generated-docs");
  assert.equal(docs.class, "A");
  assert.equal(docs.root, "live");
  assert.deepEqual(docs.args, ["scripts/generate-index.mjs", "--check", "--root", "{contentRoot}"]);
  assert.equal(docs.deferred, undefined);
  const calls = [];
  const spawn = (command, args, options) => { calls.push({ command, args, options }); return fakeSpawn()(command, args); };
  const a = await runScans(plan, deps({ ...fs, spawn, classes: ["A"] }));
  await runScans(plan, deps({ ...fs, spawn, classes: ["B"], priorClassA: a }));
  const run = calls.find((c) => c.args[0] === "scripts/generate-index.mjs");
  assert.equal(path.normalize(run.options.cwd), path.normalize(LIVE), "runs in the trusted checkout");
  assert.deepEqual(run.args.slice(1), ["--check", "--root", CONTENT]);
  // No separate trusted checkout: deferred as requiring a trusted-root run, never executed.
  const noTrusted = planScans({ changed: ["scripts/generate-index.mjs"], contentRoot: CONTENT, liveRoot: CONTENT, ...fakeFs(trusted), platform: "win32", includeTests: false });
  const d = noTrusted.scans.find((s) => s.id === "generated-docs");
  assert.match(d.deferred, /trusted-root run/);
  const ran = [];
  const r = await runScans(noTrusted, deps({ ...fakeFs(trusted), spawn: fakeSpawn({ log: ran }), classes: ["A", "B"] }));
  assert.equal(r.scans.find((s) => s.id === "generated-docs").status, "deferred");
  assert.ok(!ran.some((c) => c.includes("--root")), "the generator is never executed (a --check syntax pass is not execution)");
  assert.equal(r.ok, false);
});

test("class A loads the YAML and TOML parsers from the runner's own package, never from the content root", async () => {
  const wf = ".github/workflows/ci.yml";
  const evil = { [wf]: "a: b\n", "scripts/ci/workflow-yaml.mjs": "throw new Error('content-root code executed');", "c.toml": "a = 1\n" };
  const fs = fakeFs(evil, evil);
  const plan = planScans({ changed: [wf, "c.toml"], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32", includeTests: false });
  const { loadToml, ...rest } = deps({ ...fs, classes: ["A"] });
  const result = await runScans(plan, rest); // default parsers
  assert.equal(result.scans.find((s) => s.id === "yaml-parse").status, "pass", JSON.stringify(result.scans.find((s) => s.id === "yaml-parse")));
  assert.equal(result.scans.find((s) => s.id === "toml-parse").status, "pass", JSON.stringify(result.scans.find((s) => s.id === "toml-parse")));
  // The strict parser really is in force (a tab is rejected), proving the trusted copy ran.
  const badFiles = { [wf]: "a:\n\tb: c\n" };
  const badFs = fakeFs(badFiles, badFiles);
  const badPlan = planScans({ changed: [wf], contentRoot: CONTENT, liveRoot: LIVE, ...badFs, platform: "win32", includeTests: false });
  const bad = await runScans(badPlan, { ...deps({ ...badFs }), classes: ["A"] });
  assert.equal(bad.scans.find((s) => s.id === "yaml-parse").status, "fail");
});

test("class B evidence binds to the input content and to a real class A run", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  assert.match(plan.inputDigest, /^[0-9a-f]{64}$/);
  const a = await runScans(plan, deps({ ...fs, classes: ["A"] }));
  assert.equal(a.inputDigest, plan.inputDigest);
  // Same scan descriptors, different file content: the evidence is refused.
  const changedFs = fakeFs({ ...crateFiles, "crates/foo/src/lib.rs": "pub fn g() {}\n" }, {});
  const other = planScans({ changed: ["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], contentRoot: CONTENT, liveRoot: LIVE, ...changedFs, platform: "win32" });
  assert.equal(other.classDigests.A, plan.classDigests.A);
  assert.notEqual(other.inputDigest, plan.inputDigest);
  const refused = await runScans(other, deps({ ...changedFs, classes: ["B"], priorClassA: a }));
  assert.ok(refused.scans.every((s) => s.code === "CLASS_A_REQUIRED"));
  assert.equal((await runScans(plan, deps({ ...fs, classes: ["B"], priorClassA: { ...a, inputDigest: null } }))).scans.every((s) => s.code === "CLASS_A_REQUIRED"), true);
  assert.equal((await runScans(plan, deps({ ...fs, classes: ["B"], priorClassA: { ...a, classes: ["B"] } }))).scans.every((s) => s.code === "CLASS_A_REQUIRED"), true);
  // Excluding every class A scan does not unlock class B.
  const excluded = await runScans(plan, deps({ ...fs, exclude: (s) => s.class === "A" }));
  assert.ok(excluded.scans.filter((s) => s.class === "B").every((s) => s.code === "CLASS_A_REQUIRED"));
  // A plan with zero class A scans needs explicit prior evidence.
  // (No advisory-exception set in this tree: that scan is the one class A scan every run plans.)
  const swiftOnly = fakeFs({ "swift/a.swift": "", "Package.swift": "" }, { "swift/a.swift": "", "Package.swift": "" });
  const swift = planScans({ changed: ["swift/a.swift"], contentRoot: CONTENT, liveRoot: LIVE, ...swiftOnly, platform: "darwin" });
  assert.deepEqual(swift.scans.filter((s) => s.class === "A").map((s) => s.id), ["secret-scan", "swift-lock"], "a Swift-only plan has two class A scans, both file-only");
  const swiftFs = fakeFs({ ...crateFiles, "swift/a.swift": "", "Package.swift": "" }, {});
  const bare = await runScans(swift, deps({ ...swiftFs, classes: ["B"] }));
  assert.ok(bare.scans.length > 0 && bare.scans.every((s) => s.code === "CLASS_A_REQUIRED"));
  const evidence = await runScans(swift, deps({ ...swiftFs, classes: ["A"] }));
  const ok = await runScans(swift, deps({ ...swiftFs, classes: ["B"], priorClassA: evidence }));
  // The evidence unlocks class B; a Swift compile outside the broker route is then refused, never run.
  assert.ok(ok.scans.length > 0 && ok.scans.every((s) => s.status === "fail" && s.code === "RK_NATIVE_ALLOWANCE_REQUIRED"), JSON.stringify(ok.scans));
});

test("a Swift compile outside the resource-controlled broker route is refused and no compiler starts", async () => {
  const swiftOnly = fakeFs({ "app/mac/Pkg/Package.swift": "", "app/mac/Pkg/Sources/a.swift": "" }, { "app/mac/Pkg/Package.swift": "", "app/mac/Pkg/Sources/a.swift": "" });
  const plan = planScans({ changed: ["app/mac/Pkg/Package.swift"], contentRoot: CONTENT, liveRoot: LIVE, ...swiftOnly, platform: "darwin" });
  const evidence = await runScans(plan, deps({ ...swiftOnly, classes: ["A"] }));
  const log = [];
  const result = await runScans(plan, deps({ ...swiftOnly, classes: ["B"], priorClassA: evidence, spawn: fakeSpawn({ log }) }));
  assert.equal(result.ok, false);
  assert.ok(result.scans.length > 0 && result.scans.every((s) => s.status === "fail" && s.code === "RK_NATIVE_ALLOWANCE_REQUIRED"), JSON.stringify(result.scans));
  assert.ok(!log.some((c) => path.basename(c[0]) === "swift" && c[1] === "build"));
});

test("class A pnpm scans disable .pnpmfile hooks and lifecycle scripts", () => {
  const extra = { "packages/p/package.json": '{"license":"MIT"}' };
  const { plan } = planFor(["packages/p/package.json"], extra);
  const install = plan.scans.find((s) => s.id === "pnpm-lockfile");
  assert.deepEqual(install.args, ["install", "--frozen-lockfile", "--lockfile-only", "--ignore-pnpmfile", "--ignore-scripts"]);
  for (const id of ["pnpm-lockfile", "pnpm-audit"]) {
    const env = plan.scans.find((s) => s.id === id).env;
    for (const key of ["npm_config_ignore_pnpmfile", "npm_config_ignore_scripts", "pnpm_config_ignore_pnpmfile", "pnpm_config_ignore_scripts"]) assert.equal(env[key], "true", `${id} ${key}`);
  }
});

test("path containment is physical: a symlink whose real path leaves the content root is refused", async () => {
  const files = { "link/x.mjs": "", "ok.mjs": "" };
  const base = fakeFs(files, files);
  const realpath = (p) => (norm(p).includes("/link/") ? "/elsewhere/x.mjs" : p === CONTENT ? p : p);
  const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: LIVE, ...base, realpath, platform: "win32", includeTests: false });
  assert.deepEqual(plan.scans.filter((s) => s.id.startsWith("node-check:")).map((s) => s.id), ["node-check:ok.mjs"]);
  const refused = plan.scans.find((s) => s.id.startsWith("path-policy:"));
  assert.match(refused.detail, /symlink/);
  const log = [];
  const result = await runScans(plan, deps({ ...base, spawn: fakeSpawn({ log }), classes: ["A"] }));
  assert.equal(result.ok, false);
  assert.ok(!log.some((c) => c.some((a) => a.includes("link"))));
  // An unresolvable real path is refused too.
  const broken = planScans({ changed: ["ok.mjs"], contentRoot: CONTENT, liveRoot: LIVE, ...base, realpath: () => { throw new Error("EACCES"); }, platform: "win32", includeTests: false });
  assert.ok(broken.scans.some((s) => s.id.startsWith("path-policy:")) && !broken.scans.some((s) => s.id.startsWith("node-check:")));
});

test("feature sets follow CI's gate: featureSets and checkFeatureSets apply independently", () => {
  const crateFeatures = {
    foo: { checkFeatureSets: [["--features", "wv2-0_38"], ["--no-default-features", "--features", "wv2-0_39"]] },
  };
  const { plan } = planFor(["crates/foo/src/lib.rs"], {}, { crateFeatures });
  const args = (id) => plan.scans.find((s) => s.id === id)?.args ?? [];
  assert.ok(!plan.scans.some((s) => s.args.includes("--all-features")), "no --all-features when the crate declares its check sets");
  assert.ok(args("check-features:foo:0").includes("wv2-0_38"));
  assert.ok(args("check-features:foo:1").includes("wv2-0_39"));
  assert.ok(plan.scans.some((s) => s.id === "clippy:foo"), "clippy with default features when no featureSets");
  const db = planFor(["crates/foo/src/lib.rs"], {}, { crateFeatures: { foo: { featureSets: [["--features", "a"], ["--features", "b"]], checkFeatureSets: [["--features", "c"]] } } }).plan;
  for (const id of ["clippy:foo:0", "clippy:foo:1", "check-features:foo:0"]) assert.ok(db.scans.some((s) => s.id === id), id);
  assert.ok(!db.scans.some((s) => s.args.includes("--all-features")));
  const all = planFor(["crates/foo/src/lib.rs"], {}, { crateFeatures: { foo: { featureSets: [["--all-features"]] } } }).plan;
  assert.ok(!all.scans.some((s) => s.id.startsWith("check-features:foo")), "an --all-features lint set needs no separate check");
});

test("vendor/ keeps upstream formatting only for files recorded verbatim in vendor/upstream-files.json", () => {
  const body = "fn  upstream_style() {}\n";
  const digest = crypto.createHash("sha256").update(body).digest("hex");
  const manifest = JSON.stringify({ files: { "vendor/up/src/lib.rs": digest, "vendor/up/src/patched.rs": digest } });
  const extra = { "vendor/upstream-files.json": manifest, "vendor/up/src/lib.rs": body, "vendor/up/src/patched.rs": "fn patched() {}\n", "vendor/up/src/new.rs": body };
  const { plan } = planFor(["vendor/up/src/lib.rs", "vendor/up/src/patched.rs", "vendor/up/src/new.rs"], extra);
  const checked = plan.scans.filter((s) => s.id.startsWith("rustfmt:")).flatMap((s) => s.args);
  assert.ok(!checked.includes("vendor/up/src/lib.rs"), "a verbatim upstream file is exempt");
  assert.ok(checked.includes("vendor/up/src/patched.rs"), "a file whose bytes differ from upstream is checked");
  assert.ok(checked.includes("vendor/up/src/new.rs"), "a file not in the manifest is checked");
});

test("declared fixture files skip only the per-file format and parse scans while their bytes match (rightkit#1291)", () => {
  const sha = (text) => crypto.createHash("sha256").update(text).digest("hex");
  const bad = { rs: "fn  broken( {\n", js: "export const = ;\n", json: "{ truncated", toml: "[broken\n" };
  const paths = { rs: "fixtures/a.rs", js: "fixtures/b.mjs", json: "fixtures/c.json", toml: "fixtures/d.toml" };
  const files = Object.fromEntries(Object.entries(paths).map(([k, p]) => [p, bad[k]]));
  const manifest = (rows) => JSON.stringify({ schema: 1, files: rows });
  const all = Object.fromEntries(Object.entries(paths).map(([k, p]) => [p, { sha256: sha(bad[k]), note: "audit known-answer input, malformed on purpose" }]));
  const scanned = (extra) => {
    const { plan } = planFor(Object.values(paths), { ...files, ...extra });
    const args = plan.scans.flatMap((x) => [...(x.args ?? []), ...(x.files ?? [])]);
    return { args, refused: plan.scans.filter((x) => x.internal === "refuse").map((x) => x.detail) };
  };
  const exempt = scanned({ ".rightkit/fixture-files.json": manifest(all) });
  for (const p of Object.values(paths)) assert.ok(!exempt.args.includes(p), `${p} is exempt while its bytes match`);
  assert.deepEqual(exempt.refused, []);
  // An edited file no longer matches its digest: it is checked again.
  const edited = scanned({ ".rightkit/fixture-files.json": manifest(all), [paths.json]: "{ changed" });
  assert.ok(edited.args.includes(paths.json) && !edited.args.includes(paths.rs));
  // Without the manifest every file is checked.
  const none = scanned({});
  for (const p of Object.values(paths)) assert.ok(none.args.includes(p), `${p} is checked without the manifest`);
  // A bad digest or an empty note refuses the manifest.
  for (const row of [{ sha256: "x".repeat(64), note: "n" }, { sha256: sha(bad.rs), note: " " }]) {
    assert.ok(scanned({ ".rightkit/fixture-files.json": manifest({ [paths.rs]: row }) }).refused.some((d) => d.startsWith(".rightkit/fixture-files.json")));
  }
});

test("a patched vendor/ file keeps upstream formatting only while its bytes match the recorded patch (rightkit#915)", () => {
  const sha = (text) => crypto.createHash("sha256").update(text).digest("hex");
  const body = "fn  patched_upstream_style() {}\n";
  const record = { base: sha("fn  upstream_style() {}\n"), sha256: sha(body), note: "vendor/up/PATCH.md" };
  const manifest = (patched) => JSON.stringify({ files: {}, patched });
  const checkedWith = (patched, bytes = body) => planFor(["vendor/up/src/lib.rs"], { "vendor/upstream-files.json": manifest(patched), "vendor/up/src/lib.rs": bytes })
    .plan.scans.filter((s) => s.id.startsWith("rustfmt:")).flatMap((s) => s.args);
  assert.ok(!checkedWith({ "vendor/up/src/lib.rs": record }).includes("vendor/up/src/lib.rs"), "a recorded patch is exempt");
  assert.ok(checkedWith({ "vendor/up/src/lib.rs": record }, "fn  edited() {}\n").includes("vendor/up/src/lib.rs"), "an edit after recording is checked");
  for (const broken of [{ ...record, base: undefined }, { ...record, base: "upstream" }, { ...record, note: undefined }, { ...record, note: "../PATCH.md" }, { ...record, sha256: undefined }]) {
    assert.ok(checkedWith({ "vendor/up/src/lib.rs": broken }).includes("vendor/up/src/lib.rs"), `an incomplete record is checked: ${JSON.stringify(broken)}`);
  }
  const outside = planFor(["crates/foo/src/lib.rs"], { "vendor/upstream-files.json": manifest({ "crates/foo/src/lib.rs": { ...record, sha256: sha(crateFiles["crates/foo/src/lib.rs"]) } }) })
    .plan.scans.filter((s) => s.id.startsWith("rustfmt:")).flatMap((s) => s.args);
  assert.ok(outside.includes("crates/foo/src/lib.rs"), "a patch record outside vendor/ exempts nothing");
});

test("generated Rust (bindgen output or an @generated marker in the first five lines) is not rustfmt-checked", () => {
  const files = {
    "crates/foo/bindings-a.rs": "/* automatically generated by rust-bindgen 0.72.1 */\npub const  X: u32 = 1;\n",
    "crates/foo/bindings-b.rs": "// stamp\n// Generated by rust-bindgen. Regenerate: see VERSIONS.md.\n/* automatically generated by rust-bindgen 0.72.1 */\n",
    "crates/foo/src/gen.rs": "// @generated by build tooling\npub fn  g() {}\n",
    "crates/foo/src/late.rs": "//\n//\n//\n//\n//\n// @generated\npub fn  l() {}\n",
    "crates/foo/src/hand.rs": "// generated code lives elsewhere\npub fn  h() {}\n",
  };
  const { plan } = planFor(Object.keys(files), files);
  const checked = plan.scans.filter((s) => s.id.startsWith("rustfmt:")).flatMap((s) => s.args);
  for (const f of ["crates/foo/bindings-a.rs", "crates/foo/bindings-b.rs", "crates/foo/src/gen.rs"]) assert.ok(!checked.includes(f), `${f} is generated`);
  assert.ok(checked.includes("crates/foo/src/late.rs"), "a marker after the fifth line does not count");
  assert.ok(checked.includes("crates/foo/src/hand.rs"), "the word 'generated' alone does not count");
});

// rustfmt runs each file under the edition its crate declares; a crate that inherits it (`edition.workspace = true`) takes the owning
// workspace root's [workspace.package] edition (Pulse core/examples/chat_vectors.rs uses let-chains, Ember has 40 such manifests).
const rustfmtEditions = (plan) => Object.fromEntries(plan.scans.filter((s) => s.id.startsWith("rustfmt:")).map((s) => [s.id.slice("rustfmt:".length), s.args.filter((a) => a.endsWith(".rs"))]));
const editionRefusals = (plan) => plan.scans.filter((s) => s.internal === "refuse" && /rustfmt edition/.test(s.detail));

test("rustfmt edition: edition.workspace = true resolves through the owning workspace root, in both manifest spellings", () => {
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["core", "tools/*"]\n\n[workspace.package]\nversion = "1.0.0"\nedition = "2024"\n',
    "core/Cargo.toml": '[package]\nname = "core"\nedition.workspace = true\n',
    "core/examples/chat_vectors.rs": "fn main() { if let Some(a) = b() && a {} }\n",
    "tools/dotted/Cargo.toml": '[package]\nname = "dotted"\nedition.workspace = true # inherited\n',
    "tools/dotted/src/lib.rs": "pub fn d() {}\n",
    "tools/inline/Cargo.toml": '[package]\nname = "inline"\nedition = { workspace = true }\n',
    "tools/inline/src/lib.rs": "pub fn i() {}\n",
    "tools/literal/Cargo.toml": '[package]\nname = "literal"\nedition = "2018"\n',
    "tools/literal/src/lib.rs": "pub fn l() {}\n",
  };
  const { plan } = planFor(Object.keys(files).filter((f) => f.endsWith(".rs")), files);
  assert.deepEqual(rustfmtEditions(plan), {
    2018: ["tools/literal/src/lib.rs"],
    2024: ["core/examples/chat_vectors.rs", "tools/dotted/src/lib.rs", "tools/inline/src/lib.rs"],
  }, "inherited editions are the workspace's, a literal edition is the crate's own");
  assert.deepEqual(editionRefusals(plan), []);
});

test("rustfmt edition: the nearest workspace root owns the crate, and a root package that is its own workspace inherits from itself", () => {
  const files = {
    "Cargo.toml": '[workspace]\nmembers = ["a"]\n[workspace.package]\nedition = "2024"\n',
    "apps/inner/Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n[workspace.package]\nedition = "2021"\n',
    "apps/inner/crates/m/Cargo.toml": '[package]\nname = "m"\nedition.workspace = true\n',
    "apps/inner/crates/m/src/lib.rs": "pub fn m() {}\n",
    "solo/Cargo.toml": '[package]\nname = "solo"\nedition.workspace = true\n[workspace]\n[workspace.package]\nedition = "2018"\n',
    "solo/src/lib.rs": "pub fn s() {}\n",
    // A key under another table is not the package's edition, and a [package.metadata] edition does not hide the inheritance.
    "meta/Cargo.toml": '[package]\nname = "meta"\nedition.workspace = true\n[package.metadata.docs]\nedition = "2015"\n[dependencies.x]\nedition = "2015"\n',
    "meta/src/lib.rs": "pub fn t() {}\n",
  };
  const { plan } = planFor(Object.keys(files).filter((f) => f.endsWith(".rs")), files);
  assert.deepEqual(rustfmtEditions(plan), { 2018: ["solo/src/lib.rs"], 2021: ["apps/inner/crates/m/src/lib.rs"], 2024: ["meta/src/lib.rs"] });
});

test("rustfmt edition: an inheritance that cannot be followed fails the gate with a finding and is never rustfmt-checked under 2021", async () => {
  const files = {
    // No workspace anywhere above the crate (the shared fixture's root manifest declares one).
    "Cargo.toml": "# no workspace\n",
    "lone/Cargo.toml": '[package]\nname = "lone"\nedition.workspace = true\n',
    "lone/src/lib.rs": "pub fn l() {}\n",
    "lone/src/more.rs": "pub fn m() {}\n",
    // A workspace root that declares no [workspace.package] edition, and one whose edition is not a literal year.
    "ws/Cargo.toml": '[workspace]\nmembers = ["noedition"]\n[workspace.package]\nversion = "1.0.0"\n',
    "ws/noedition/Cargo.toml": '[package]\nname = "noedition"\nedition = { workspace = true }\n',
    "ws/noedition/src/lib.rs": "pub fn n() {}\n",
    "ok/Cargo.toml": '[package]\nname = "ok"\nedition = "2021"\n',
    "ok/src/lib.rs": "pub fn o() {}\n",
  };
  const { fs, plan } = planFor(Object.keys(files).filter((f) => f.endsWith(".rs")), files);
  assert.deepEqual(rustfmtEditions(plan), { 2021: ["ok/src/lib.rs"] }, "the unresolvable crates' files are not checked under a guessed edition");
  const refusals = editionRefusals(plan);
  assert.equal(refusals.length, 2, "one finding per manifest, not per file");
  assert.ok(refusals.every((r) => r.class === "A" && r.id.startsWith("path-policy:")));
  assert.match(refusals.map((r) => r.detail).join("\n"), /rustfmt edition of lone\/Cargo\.toml: lone\/Cargo\.toml sets edition\.workspace = true, but no Cargo\.toml at or above it declares a \[workspace\]/);
  assert.match(refusals.map((r) => r.detail).join("\n"), /rustfmt edition of ws\/noedition\/Cargo\.toml: .*workspace root ws\/Cargo\.toml declares no literal \[workspace\.package\] edition/);
  const result = await runScans(plan, { ...deps({ ...fs }), classes: ["A"] });
  assert.equal(result.ok, false, "the gate fails on an edition it cannot resolve");
  const failed = scanFailures(result).join("\n");
  assert.match(failed, /lone\/Cargo\.toml/);
  assert.match(failed, /ws\/Cargo\.toml/);
});

test("rustfmt edition: an edition entry in a spelling the scan does not recognise is a finding, never a skipped line", () => {
  const files = {
    "Cargo.toml": '[workspace]\n[workspace.package]\nedition = 2024\n',
    "num/Cargo.toml": '[package]\nname = "num"\nedition = 2021\n',
    "num/src/lib.rs": "pub fn n() {}\n",
    "inherit/Cargo.toml": '[package]\nname = "inherit"\nedition.workspace = true\n',
    "inherit/src/lib.rs": "pub fn i() {}\n",
    "quoted/Cargo.toml": '[package]\nname = "quoted"\n"edition" = "2018"\n',
    "quoted/src/lib.rs": "pub fn q() {}\n",
    "off/Cargo.toml": '[package]\nname = "off"\nedition.workspace = false\n',
    "off/src/lib.rs": "pub fn o() {}\n",
  };
  const { plan } = planFor(Object.keys(files).filter((f) => f.endsWith(".rs")), files);
  assert.deepEqual(rustfmtEditions(plan), { 2018: ["quoted/src/lib.rs"] }, "a quoted key is the same key");
  const details = editionRefusals(plan).map((r) => r.detail).join("\n");
  assert.match(details, /rustfmt edition of num\/Cargo\.toml: num\/Cargo\.toml has an edition entry the scan cannot read \(edition = 2021\)/);
  assert.match(details, /rustfmt edition of off\/Cargo\.toml: off\/Cargo\.toml has an edition entry the scan cannot read \(edition\.workspace = false\)/);
  assert.match(details, /rustfmt edition of inherit\/Cargo\.toml: inherit\/Cargo\.toml sets edition\.workspace = true, but its workspace root Cargo\.toml has a \[workspace\.package\] edition entry the scan cannot read \(edition = 2024\)/);
  assert.equal(editionRefusals(plan).length, 3);
});

test("rustfmt edition: an unreadable manifest in the chain is a finding, not a default", () => {
  const files = {
    "Cargo.toml": '[workspace]\n[workspace.package]\nedition = "2024"\n',
    "a/Cargo.toml": '[package]\nname = "a"\nedition.workspace = true\n',
    "a/src/lib.rs": "pub fn a() {}\n",
    "b/Cargo.toml": '[package]\nname = "b"\nedition = "2021"\n',
    "b/src/lib.rs": "pub fn b() {}\n",
  };
  const base = fakeFs(files, files);
  const unreadable = (target) => ({ ...base, readFile: (p) => { if (norm(p) === norm(path.join(CONTENT, target))) throw new Error("EACCES: permission denied"); return base.readFile(p); } });
  const member = planScans({ changed: ["a/src/lib.rs"], contentRoot: CONTENT, liveRoot: LIVE, ...unreadable("a/Cargo.toml"), platform: "linux" });
  assert.deepEqual(rustfmtEditions(member), {});
  assert.match(editionRefusals(member)[0].detail, /a\/Cargo\.toml cannot be read \(EACCES/);
  const root = planScans({ changed: ["a/src/lib.rs", "b/src/lib.rs"], contentRoot: CONTENT, liveRoot: LIVE, ...unreadable("Cargo.toml"), platform: "linux" });
  assert.deepEqual(rustfmtEditions(root), { 2021: ["b/src/lib.rs"] });
  assert.match(editionRefusals(root)[0].detail, /sets edition\.workspace = true, but Cargo\.toml cannot be read \(EACCES/);
});

test("a crate with no default-feature clippy set keeps its default check", () => {
  const { plan } = planFor(["crates/foo/src/lib.rs"], {}, { crateFeatures: { foo: { featureSets: [["--features", "x"]], checkFeatureSets: [] } } });
  assert.ok(plan.scans.some((s) => s.id === "check:foo"));
});

test("rustScope narrows a lock-only workspace change to the crates the lock graph reaches", () => {
  const extra = { "Cargo.lock": "version = 4\n", "crates/bar/Cargo.toml": crateFiles["crates/foo/Cargo.toml"], "crates/bar/src/lib.rs": "pub fn g() {}\n" };
  const { plan } = planFor(["Cargo.lock"], extra, { listDir: () => ["foo", "bar"], rustScope: new Set(["bar"]) });
  assert.ok(plan.scans.some((s) => s.id === "clippy:bar"));
  assert.ok(!plan.scans.some((s) => s.id === "clippy:foo"));
});

test("jobs > 1 runs class B side by side by lane, reports each result, and keeps plan order in the result", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
  let running = 0; let peak = 0; const seen = [];
  const spawn = async (cmd, args) => {
    running += 1; peak = Math.max(peak, running);
    await new Promise((r) => setTimeout(r, 5));
    running -= 1;
    return { status: 0, stdout: "ok 1.0.0", stderr: "" };
  };
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), jobs: 3, onResult: (row, p) => seen.push([row.id, p.done, p.total]) });
  assert.equal(seen.length, plan.scans.length);
  assert.deepEqual(result.scans.map((r) => r.id), [...plan.scans.filter((s) => s.class === "A"), ...plan.scans.filter((s) => s.class === "B")].map((s) => s.id));
  assert.ok(peak > 1, "class B scans overlapped");
});

// ---- repository-specific units, scoping, reverse dependents and cancellation (rightkit-gate) ------------------

import { defaultSpawnAsync, killProcessTree, laneOf } from "./deterministic-scans.mjs";
import { parseLock } from "./lock-graph.mjs";

const manifest = 'edition = "2024"\nversion = "1.0.0"\nlicense = "MIT"\n';
const unitFiles = {
  "core/Cargo.toml": manifest, "core/CHANGELOG.md": "## 1.0.0\n", "core/src/lib.rs": "pub fn c() {}\n",
  "apps/ui/Cargo.toml": manifest, "apps/ui/src/main.rs": "fn main() {}\n",
};
const coreUi = [{ name: "app-core", dir: "core" }, { name: "app-ui", dir: "apps/ui" }];
const scanOf = (plan, id) => plan.scans.find((s) => s.id === id);

test("rustUnits: a changed file maps to the unit whose directory holds it, and every path uses that directory", () => {
  const { plan } = planFor(["core/src/lib.rs"], unitFiles, { rustUnits: coreUi, npmUnits: [] });
  const b = ids(plan, "B");
  for (const id of ["clippy:app-core", "doc:app-core", "test:rust:app-core"]) assert.ok(b.includes(id), id);
  assert.ok(!plan.scans.some((s) => s.id.includes("app-ui") || s.id.includes("foo")), "no other unit, no crates/ layout");
  assert.deepEqual(scanOf(plan, "license").files, ["core/Cargo.toml"]);
  assert.deepEqual(scanOf(plan, "changelog-version:app-core").files, ["core/Cargo.toml", "core/CHANGELOG.md"]);
  assert.deepEqual(scanOf(plan, "secret-scan").dirs, ["."]);
});

test("rustUnits: a workspace-wide change uses the full list, narrowed by rustScope", () => {
  const all = planFor(["Cargo.lock"], unitFiles, { rustUnits: coreUi, npmUnits: [] }).plan;
  for (const name of ["app-core", "app-ui"]) assert.ok(all.scans.some((s) => s.id === `clippy:${name}`), name);
  const narrowed = planFor(["Cargo.lock"], unitFiles, { rustUnits: coreUi, npmUnits: [], rustScope: new Set(["app-ui"]) }).plan;
  assert.ok(narrowed.scans.some((s) => s.id === "clippy:app-ui"));
  assert.ok(!narrowed.scans.some((s) => s.id === "clippy:app-core"));
});

test("rustUnits: the deepest directory wins; a root unit takes only what no other unit holds", () => {
  const nested = { "x/Cargo.toml": manifest, "x/y/Cargo.toml": manifest, "x/y/src/lib.rs": "" };
  const a = planFor(["x/y/src/lib.rs"], nested, { rustUnits: [{ name: "outer", dir: "x" }, { name: "inner", dir: "x/y" }], npmUnits: [] }).plan;
  assert.ok(a.scans.some((s) => s.id === "clippy:inner") && !a.scans.some((s) => s.id === "clippy:outer"));
  const rooted = { "Cargo.toml": manifest, "src/lib.rs": "", "sub/Cargo.toml": manifest, "sub/src/lib.rs": "" };
  const units = [{ name: "root", dir: "." }, { name: "sub", dir: "sub" }];
  const sub = planFor(["sub/src/lib.rs"], rooted, { rustUnits: units, npmUnits: [] }).plan;
  assert.ok(sub.scans.some((s) => s.id === "clippy:sub") && !sub.scans.some((s) => s.id === "clippy:root"));
  const root = planFor(["src/lib.rs"], rooted, { rustUnits: units, npmUnits: [] }).plan;
  assert.ok(root.scans.some((s) => s.id === "clippy:root") && !root.scans.some((s) => s.id === "clippy:sub"));
  assert.deepEqual(scanOf(root, "license").files, ["Cargo.toml"]);
  assert.deepEqual(scanOf(root, "secret-scan").dirs, ["."]);
});

test("rustUnits: publish false skips only the package list; a bad directory is a path-policy refusal; malformed input throws", () => {
  const p = planFor(["core/src/lib.rs"], unitFiles, { rustUnits: [{ name: "app-core", dir: "core", publish: false }], npmUnits: [], tier: "release" }).plan;
  assert.ok(!p.scans.some((s) => s.id.startsWith("cargo-package-list")), "publish: false plans no package list even in the release tier");
  const published = planFor(["core/src/lib.rs"], unitFiles, { rustUnits: [{ name: "app-core", dir: "core" }], npmUnits: [], tier: "release" }).plan;
  assert.ok(published.scans.some((s) => s.id === "cargo-package-list:app-core"), "a published crate plans it in the release tier");
  assert.ok(p.scans.some((s) => s.id === "license") && p.scans.some((s) => s.id === "clippy:app-core"));
  for (const dir of ["a b", "../x", "/abs", "a/../../b", "a&b"]) {
    const bad = planFor(["README.md"], { "README.md": "x" }, { rustUnits: [{ name: "x", dir }], npmUnits: [] }).plan;
    assert.ok(bad.scans.some((s) => s.id.startsWith("path-policy:") && /not a plain repository-relative path/.test(s.detail)), dir);
  }
  assert.throws(() => planFor(["README.md"], { "README.md": "x" }, { rustUnits: "crates" }), /array/);
  assert.throws(() => planFor(["README.md"], { "README.md": "x" }, { rustUnits: [{ name: "a" }] }), /name and dir/);
  assert.throws(() => planFor(["README.md"], { "README.md": "x" }, { rustUnits: [{ name: "a", dir: "a" }, { name: "a", dir: "b" }] }), /duplicate/);
});

test("rustUnits equal to the crates/ layout plan exactly what the default plan does", () => {
  const changed = ["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"];
  const dflt = planFor(changed).plan;
  const units = planFor(changed, {}, { rustUnits: [{ name: "foo", dir: "crates/foo" }], npmUnits: [] }).plan;
  assert.deepEqual(units.scans.map((s) => [s.id, s.command, s.class]), dflt.scans.map((s) => [s.id, s.command, s.class]));
  assert.equal(units.scanSetDigest, dflt.scanSetDigest);
});

test("npmUnits: units live anywhere, and tsc, eslint, tests, license use their directory", () => {
  const files = {
    "apps/web/package.json": '{"name":"web","license":"MIT","scripts":{"test":"x"}}', "apps/web/tsconfig.json": "{}", "apps/web/eslint.config.mjs": "", "apps/web/src/a.ts": "",
  };
  const { plan } = planFor(["apps/web/src/a.ts"], files, { rustUnits: [], npmUnits: [{ name: "web", dir: "apps/web" }] });
  assert.equal(scanOf(plan, "tsc:web").cwd, "apps/web");
  assert.equal(scanOf(plan, "eslint:web").cwd, "apps/web");
  assert.deepEqual(scanOf(plan, "test:npm:web").args, ["--dir", "apps/web", "run", "test"]);
  assert.deepEqual(scanOf(plan, "license").files, ["apps/web/package.json"]);
  assert.ok(!plan.scans.some((s) => /clippy|cargo/.test(s.id)));
  const wide = planFor(["package.json"], { ...files, "package.json": "{}" }, { rustUnits: [], npmUnits: [{ name: "web", dir: "apps/web" }] }).plan;
  assert.ok(wide.scans.some((s) => s.id === "tsc:web"), "a root pnpm file change puts every unit in scope");
});

test("cargoDir: cargo scans run in the workspace directory and its lock and config files are the workspace-wide ones", () => {
  const files = { "ws/core/Cargo.toml": manifest, "ws/core/src/lib.rs": "", "ws/ui/Cargo.toml": manifest, "ws/ui/src/lib.rs": "", "ws/Cargo.lock": "version = 4\n" };
  const opts = { rustUnits: [{ name: "a", dir: "ws/core" }, { name: "b", dir: "ws/ui" }], npmUnits: [], cargoDir: "ws" };
  const one = planFor(["ws/core/src/lib.rs"], files, opts).plan;
  assert.ok(one.scans.some((s) => s.id === "clippy:a") && !one.scans.some((s) => s.id === "clippy:b"));
  for (const s of one.scans.filter((x) => x.tool === "rustright")) assert.equal(s.cwd, "ws", s.id);
  const lock = planFor(["ws/Cargo.lock"], files, opts).plan;
  assert.ok(lock.scans.some((s) => s.id === "clippy:a") && lock.scans.some((s) => s.id === "clippy:b"));
  const stray = planFor(["Cargo.lock"], files, opts).plan;
  assert.ok(!stray.scans.some((s) => s.id.startsWith("clippy:")), "a lock outside the workspace is not workspace-wide for it");
  assert.ok(planFor(["crates/foo/src/lib.rs"]).plan.scans.every((s) => s.cwd === undefined), "no cwd by default");
  assert.throws(() => planFor(["README.md"], { "README.md": "x" }, { cargoDir: "../x" }), /cargoDir/);
});

test("generated-docs runs only when a changed file is an input of scripts/generate-index.mjs", () => {
  const extra = {
    "scripts/generate-index.mjs": "", "scripts/generate-port-matrix.mjs": "", "Cargo.toml": "[workspace]\n", "INDEX.md": "x", "README.md": "x", "docs/ADOPTION.md": "x", "docs/CAPABILITY-MAP.md": "x",
    "docs/PORT-MATRIX.md": "x", "docs/port-matrix.html": "x", "docs/port-matrix.json": "{}",
    "crates/foo/README.md": "x", "packages/p/README.md": "x", "packages/p/package.json": '{"license":"MIT"}', "packages/p/src/a.ts": "",
    "packages/release/rightkit-versions.json": "{}", "packages/release/rightkit-ownership.json": "{}", "packages/release/ownership-availability.mjs": "",
  };
  const has = (f) => planFor([f], extra).plan.scans.some((s) => s.id === "generated-docs");
  for (const f of ["crates/foo/Cargo.toml", "crates/foo/README.md", "packages/p/package.json", "packages/p/README.md", "Cargo.toml", "packages/release/rightkit-versions.json",
    "packages/release/rightkit-ownership.json", "packages/release/ownership-availability.mjs", "scripts/generate-index.mjs", "scripts/generate-port-matrix.mjs", "INDEX.md", "docs/ADOPTION.md",
    "docs/CAPABILITY-MAP.md", "docs/PORT-MATRIX.md", "docs/port-matrix.html", "docs/port-matrix.json"]) {
    assert.ok(has(f), `${f} is a generator input`);
  }
  for (const f of ["crates/foo/src/lib.rs", "crates/foo/CHANGELOG.md", "packages/p/src/a.ts", "README.md"]) assert.ok(!has(f), `${f} is not`);
});

test("reverse dependents: a crate that depends on one in scope gets a check-dependent scan in the compile lane", () => {
  const lock = parseLock('[[package]]\nname = "foo"\nversion = "1.2.3"\n\n[[package]]\nname = "bar"\nversion = "1.0.0"\ndependencies = [\n "foo",\n]\n\n[[package]]\nname = "baz"\nversion = "1.0.0"\ndependencies = [\n "bar 1.0.0",\n]\n\n[[package]]\nname = "qux"\nversion = "1.0.0"\n');
  const extra = Object.fromEntries(["bar", "baz", "qux"].flatMap((n) => [[`crates/${n}/Cargo.toml`, manifest], [`crates/${n}/src/lib.rs`, ""]]));
  const listDir = () => ["foo", "bar", "baz", "qux"];
  const dep = (changed, opts = {}) => planFor(changed, extra, { listDir, rustLock: lock, ...opts }).plan;
  const p = dep(["crates/foo/src/lib.rs"]);
  assert.deepEqual(ids(p).filter((i) => i.startsWith("check-dependent:")), ["check-dependent:bar", "check-dependent:baz"]);
  assert.deepEqual(withoutReleaseOutput(scanOf(p, "check-dependent:bar").args), ["cargo", "check", "--keep-going", "-p", "bar", "--all-targets", "--locked"]);
  assert.equal(scanOf(p, "check-dependent:bar").class, "B");
  assert.equal(scanClassOf("check-dependent:bar"), "B");
  assert.equal(laneOf({ id: "check-dependent:bar" }), "compile");
  assert.ok(!p.scans.some((s) => s.id === "clippy:bar"), "a dependent is compiled, not linted or tested");
  // A dependent that is itself in scope is not repeated; an unreachable crate is never a dependent.
  assert.deepEqual(ids(dep(["crates/foo/src/lib.rs", "crates/bar/src/lib.rs"])).filter((i) => i.startsWith("check-dependent:")), ["check-dependent:baz"]);
  assert.deepEqual(ids(planFor(["crates/foo/src/lib.rs"], extra, { listDir }).plan).filter((i) => i.startsWith("check-dependent:")), [], "no lock graph, none planned");
  // The same through units.
  const units = ["foo", "bar", "baz", "qux"].map((name) => ({ name, dir: `crates/${name}` }));
  assert.deepEqual(ids(dep(["crates/foo/src/lib.rs"], { rustUnits: units, npmUnits: [] })).filter((i) => i.startsWith("check-dependent:")), ["check-dependent:bar", "check-dependent:baz"]);
  // Without a compile grant a dependent check is deferred like every other broker scan.
  assert.ok(dep(["crates/foo/src/lib.rs"], { localCompile: false }).deferred.includes("check-dependent:bar"));
});

test("cancellation: an aborted signal stops scheduling, reaches the running scan, and leaves every unfinished scan not-run", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const ac = new AbortController(); const log = []; const signals = [];
  const spawn = async (command, args, options) => {
    log.push([command, ...args]);
    if (args.includes("deny")) {
      signals.push(options.signal);
      setTimeout(() => ac.abort(), 5);
      await new Promise((r) => options.signal.addEventListener("abort", r, { once: true }));
      return { status: null, stdout: "", stderr: "", error: new Error("cancelled") };
    }
    return fakeSpawn()(command, args);
  };
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), signal: ac.signal });
  // The scan receives a signal that follows the run's (combined with its own time limit), not the run's signal object itself.
  assert.equal(signals.length, 1);
  assert.equal(signals[0].aborted, true, "the run's abort reached the running scan");
  assert.equal(result.cancelled, true);
  assert.equal(result.ok, false);
  const row = (id) => result.scans.find((s) => s.id === id);
  assert.equal(row("cargo-deny").status, "not-run");
  assert.equal(row("cargo-deny").code, "CANCELLED");
  assert.equal(row("cargo-audit").code, "CANCELLED");
  assert.ok(result.scans.filter((s) => s.class === "B").every((s) => s.code === "CANCELLED"));
  assert.equal(result.scans.length, plan.scans.length, "every scan is listed");
  assert.ok(!log.some((c) => c.includes("clippy") || c.includes("audit")), "nothing started after the abort");
  assert.ok(scanFailures(result).some((l) => l.startsWith("cargo-audit") && /not run/.test(l)));
  // Not cancelled: the result shape is unchanged.
  const normal = await runScans(plan, deps({ ...fs }));
  assert.equal("cancelled" in normal, false);
});

test("cancellation: defaultSpawnAsync kills a running child on abort and never starts one when already aborted", async () => {
  const ac = new AbortController();
  const started = Date.now();
  const running = defaultSpawnAsync(process.execPath, ["-e", "setTimeout(() => {}, 60000)"], { signal: ac.signal });
  setTimeout(() => ac.abort(), 300);
  const r = await running;
  assert.equal(r.cancelled, true);
  assert.ok(r.error);
  assert.ok(Date.now() - started < 30000, "the child did not run to its 60 s timer");
  const pre = await defaultSpawnAsync(process.execPath, ["-e", "process.exit(0)"], { signal: ac.signal });
  assert.equal(pre.cancelled, true);
  assert.equal(pre.status, null);
});

test("killProcessTree: taskkill /T /F on Windows, the process group elsewhere", () => {
  const calls = [];
  killProcessTree({ pid: 123 }, { platform: "win32", run: (...a) => calls.push(a) });
  assert.deepEqual(calls[0].slice(0, 2), ["taskkill", ["/T", "/F", "/PID", "123"]]);
  const sent = [];
  killProcessTree({ pid: 77 }, { platform: "linux", kill: (pid, sig) => sent.push([pid, sig]) });
  assert.deepEqual(sent, [[-77, "SIGKILL"]]);
  let direct = null;
  killProcessTree({ pid: 78, kill: (sig) => { direct = sig; } }, { platform: "linux", kill: () => { throw new Error("ESRCH"); } });
  assert.equal(direct, "SIGKILL", "falls back to the child itself");
  killProcessTree({}, { platform: "win32", run: () => { throw new Error("no pid: not called"); } });
});

// ---- gate result cache ----------------------------------------------------------------------------------------

function memCache(digest) {
  const store = new Map();
  return { store, digest, read: (k) => store.get(k) ?? null, write: (k, row) => store.set(k, { key: k, at: "2026-10-22T10:00:00.000Z", row }) };
}
const bRows = (r) => r.scans.filter((s) => s.class === "B");
const spawned = (log, word) => log.filter((l) => l.some((a) => String(a).includes(word)) && !l.some((a) => String(a).includes("version"))).length;

test("cache: identical inputs hit; every pass with a digest is stored, class A included; the hit is reported as a pass; a null digest opts out", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  // The caller's digest decides: here the live checks (deny, audit) opt out, everything else is cacheable.
  const cache = memCache((s) => (/^(cargo-deny|cargo-audit)/.test(s.id) ? null : "digest-1"));
  const first = await runScans(plan, deps({ ...fs, cache }));
  assert.equal(first.ok, true, JSON.stringify(scanFailures(first)));
  assert.deepEqual(first.cacheHits, []);
  const cacheable = (r) => r.scans.filter((s) => s.status === "pass" && !s.internal && !/^(cargo-deny|cargo-audit)/.test(s.id) && plan.scans.find((p) => p.id === s.id && !p.internal));
  for (const { id } of cacheable(first)) assert.ok([...cache.store.values()].some((e) => e.row.id === id && e.row.status === "pass"), `${id}: a tool-run pass with a digest is stored`);
  assert.ok(cacheable(first).some((s) => s.class === "A"), "class A tool scans are among them");
  const log = [];
  const second = await runScans(plan, deps({ ...fs, cache, spawn: fakeSpawn({ log }) }));
  assert.equal(second.ok, true);
  for (const id of [...cacheable(second).map((r) => r.id), "changelog-version:foo", "license", "secret-scan"]) assert.ok(second.cacheHits.includes(id), `${id}: identical inputs hit`);
  assert.ok(!second.cacheHits.some((id) => /^(cargo-deny|cargo-audit)/.test(id)));
  assert.ok(bRows(second).every((r) => r.status === "pass" && r.cached === true && r.detail === "cached 2026-10-22"));
  assert.equal(spawned(log, "clippy") + spawned(log, "test"), 0, "no cached scan was spawned");
  assert.equal(second.scanSetDigest, plan.scanSetDigest);
  assert.ok(second.scans.filter((r) => /^(cargo-deny|cargo-audit)/.test(r.id)).every((r) => !r.cached), "the live checks ran again");
  assert.ok(spawned(log, "deny") > 0 && spawned(log, "audit") > 0, "deny and audit were spawned again");
});

test("cache: a changed input digest (a closure member's tree id) is a miss", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
  let member = "tree-1";
  const cache = memCache(() => `foo+${member}`);
  await runScans(plan, deps({ ...fs, cache }));
  member = "tree-2";
  const log = [];
  const again = await runScans(plan, deps({ ...fs, cache, spawn: fakeSpawn({ log }) }));
  assert.deepEqual(again.cacheHits, []);
  assert.ok(spawned(log, "clippy") > 0, "the scan reran");
});

test("cache: a changed tool version is a miss", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
  const cache = memCache(() => "d");
  await runScans(plan, deps({ ...fs, cache }));
  const newer = (command, args) => (args.some((a) => String(a).includes("version")) ? { status: 0, stdout: "tool 2.0.0\n", stderr: "" } : { status: 0, stdout: "", stderr: "" });
  const again = await runScans(plan, deps({ ...fs, cache, spawn: newer }));
  assert.deepEqual(again.cacheHits, ["advisory-exceptions", "changelog-version:foo", "license", "secret-scan"], "only the internal checks, which run no tool, are reused");
  assert.ok(bRows(again).every((r) => r.status === "pass" && !r.cached));
});

test("cache: a changed command is a miss", async () => {
  const one = planFor(["crates/foo/src/lib.rs"]);
  const cache = memCache(() => "d");
  await runScans(one.plan, deps({ ...one.fs, cache }));
  const two = planFor(["crates/foo/src/lib.rs"], {}, { crateFeatures: { foo: { featureSets: [["--features", "x"]] } } });
  assert.notEqual(one.plan.scans.find((s) => s.id === "clippy:foo").command, two.plan.scans.find((s) => s.id === "clippy:foo").command);
  const again = await runScans(two.plan, deps({ ...two.fs, cache }));
  assert.ok(!again.cacheHits.includes("clippy:foo"));
});

test("cache: a failure with no compile diagnostics is never cached, and a null digest is never cached", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
  const cache = memCache(() => "d");
  const bad = await runScans(plan, deps({ ...fs, cache, spawn: fakeSpawn({ failing: ["clippy"] }) }));
  assert.equal(bad.ok, false);
  assert.ok(![...cache.store.values()].some((e) => e.row.id === "clippy:foo"), "the failing scan left no entry");
  assert.ok(![...cache.store.values()].some((e) => e.row.status === "fail"));
  const log = [];
  const good = await runScans(plan, deps({ ...fs, cache, spawn: fakeSpawn({ log }) }));
  assert.ok(!good.cacheHits.includes("clippy:foo"));
  assert.ok(spawned(log, "clippy") > 0);
  const none = memCache(() => null);
  await runScans(plan, deps({ ...fs, cache: none }));
  assert.equal(none.store.size, 0);
});

test("cache: a corrupt or foreign entry is a miss; the key covers id, command, tool version, env and digest", async () => {
  const base = { id: "clippy:a", command: "c", toolVersion: "1", env: {}, inheritedEnv: inheritedEnvDigest({ CI: "false" }), digest: "d" };
  const key = scanCacheKey(base);
  assert.match(key, /^[0-9a-f]{64}$/);
  for (const change of [{ id: "clippy:b" }, { command: "c2" }, { toolVersion: "2" }, { env: { A: "1" } }, { inheritedEnv: inheritedEnvDigest({ CI: "true" }) }, { digest: "d2" }]) assert.notEqual(scanCacheKey({ ...base, ...change }), key);
  assert.throws(() => scanCacheKey({ ...base, inheritedEnv: undefined }), /inheritedEnv/, "a key without the inherited environment digest is refused");
  const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
  const foreign = { digest: () => "d", read: () => ({ key: "other", at: "x", row: { status: "pass" } }), write() {} };
  const r = await runScans(plan, deps({ ...fs, cache: foreign }));
  assert.deepEqual(r.cacheHits, []);
});

test("fileScanCache: round trip, atomic file named by key, garbage and bad keys are misses", () => {
  const dir = mkdtempSync(path.join(process.env.RK_GATE_TMPDIR || os.tmpdir(), "rk-cache-test-"));
  try {
    const cache = fileScanCache(path.join(dir, "rightkit-gate-cache"), { now: () => new Date("2026-10-22T01:02:03.000Z") });
    const key = "a".repeat(64);
    assert.equal(cache.read(key), null);
    cache.write(key, { id: "x", status: "pass" });
    assert.deepEqual(cache.read(key), { key, at: "2026-10-22T01:02:03.000Z", row: { id: "x", status: "pass" } });
    writeFileSync(path.join(dir, "rightkit-gate-cache", `${"b".repeat(64)}.json`), "{nope");
    assert.equal(cache.read("b".repeat(64)), null);
    cache.write("../escape", { id: "x" });
    assert.equal(cache.read("../escape"), null);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("cache: the inherited environment is part of the key (CI=false then CI=true is a miss; RUSTFLAGS too); volatile names are not", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
  const cache = memCache((s) => (s.class === "A" ? null : "d"));
  await runScans(plan, deps({ ...fs, cache, env: { CI: "false", PATH: "/bin" } }));
  const sameLog = [];
  const same = await runScans(plan, deps({ ...fs, cache, env: { PATH: "/bin", CI: "false" }, spawn: fakeSpawn({ log: sameLog }) }));
  assert.deepEqual(same.cacheHits, bRows(same).map((r) => r.id).sort(), "an identical environment still hits");
  const log = [];
  const flipped = await runScans(plan, deps({ ...fs, cache, env: { CI: "true", PATH: "/bin" }, spawn: fakeSpawn({ log }) }));
  assert.deepEqual(flipped.cacheHits, [], "CI=true must not reuse a pass recorded under CI=false");
  assert.ok(spawned(log, "clippy") > 0, "the clippy scan ran again");
  const flags = await runScans(plan, deps({ ...fs, cache, env: { CI: "true", PATH: "/bin", RUSTFLAGS: "--cfg x" }, spawn: fakeSpawn({}) }));
  assert.deepEqual(flags.cacheHits, [], "a new RUSTFLAGS is a miss");
  const added = await runScans(plan, deps({ ...fs, cache, env: { CI: "true", PATH: "/bin" }, spawn: fakeSpawn({}) }));
  assert.deepEqual(added.cacheHits, bRows(added).map((r) => r.id).sort(), "the CI=true run itself was stored");
  // Only build-relevant names are in the digest: a session id, a socket, a temp dir, a prompt or PATH itself never changes a verdict.
  const noise = { PWD: "/a", OLDPWD: "/b", SHLVL: "2", _: "/x", PROMPT: "p", PS1: "q", TERM_SESSION_ID: "t", WT_SESSION: "w", WEZTERM_PANE: "9", SSH_AUTH_SOCK: "/s", CLAUDE_CODE_SESSION_ID: "z", CLAUDE_CODE_MESSAGING_SOCKET: "\\\\.\\pipe\\x", RANDOM: "42", TEMP: "C:\\t", TMPDIR: "/tmp/x", PATH: "/other", FOO: "1", RK_GATE_JOBS: "8", RUSTRIGHT_QUIET_LEASE: "q-1" };
  assert.equal(inheritedEnvDigest({ CI: "true" }), inheritedEnvDigest({ CI: "true", ...noise }), "non-build names do not change the digest");
  for (const [name, value] of [["RUSTFLAGS", "-C x"], ["CARGO_BUILD_JOBS", "2"], ["RUSTUP_TOOLCHAIN", "1.98.0"], ["SCCACHE_DIR", "/s"], ["RK_LOCAL_BUILD", "1"], ["RIGHTKIT_REQUIRE_DESKTOP", "1"], ["NODE_OPTIONS", "--x"], ["npm_config_registry", "r"], ["CC", "clang"], ["MACOSX_DEPLOYMENT_TARGET", "13"]]) {
    assert.notEqual(inheritedEnvDigest({ CI: "true" }), inheritedEnvDigest({ CI: "true", [name]: value }), `${name} is a build input`);
  }
  assert.notEqual(inheritedEnvDigest({ CI: "true" }), inheritedEnvDigest({ CI: "True" }));
  assert.equal(inheritedEnvDigest({ rustflags: "-C x" }), inheritedEnvDigest({ RUSTFLAGS: "-C x" }), "names compare case-insensitively (Windows)");
});

// ---- requiredScanIds agrees with planScans ---------------------------------------------------------------------------

test("requiredScanIds: every id it requires is planned by planScans, and the per-crate ids agree exactly, for the local qualification plan", () => {
  const variants = [
    {},
    { foo: { featureSets: [["--features", "a"], ["--all-features"]] }, bar: { featureSets: [[], ["--features", "x"]], checkFeatureSets: [["--features", "y"], []] } },
    { foo: { featureSets: [["--features", "a"]], checkFeatureSets: [["--features", "b"], ["--features", "c"]] }, bar: { alsoSerial: true, featureSets: [[]] } },
    { foo: { featureSets: [["--all-features"]] } },
  ];
  for (const withLib of [true, false]) for (const crateFeatures of variants) {
    const all = {
      ...crateFiles,
      "crates/bar/Cargo.toml": 'edition = "2021"\nversion = "0.1.0"\nlicense = "MIT"\n', "crates/bar/src/main.rs": "fn main() {}\n",
      ".github/workflows/ci.yml": "a: b", "scripts/generate-index.mjs": "", "INDEX.md": "x", "package.json": "{}", "ci/gate.config.json": "{}",
      "packages/release/rightkit-ownership.json": "{}", "crates/rightkit-ownership/catalog/ownership-catalog.json": "{}",
    };
    if (!withLib) delete all["crates/foo/src/lib.rs"];
    const fs = fakeFs(all, all);
    const plan = planScans({ changed: Object.keys(all), contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32", includeTests: true, crateFeatures, localCompile: true, tier: "release", cargoCommand: ["rustright", "cargo"] });
    const planned = new Set(ids(plan));
    const required = requiredScanIds({ units: ["foo", "bar"], crateFeatures, exists: (p) => fs.exists(path.join(CONTENT, p)), includeTests: true, declaredFeaturesOf: (name) => allFeatureNamesOf(all[`crates/${name}/Cargo.toml`]) });
    for (const id of required) assert.ok(planned.has(id), id + " is required but not planned (lib=" + withLib + ", " + JSON.stringify(crateFeatures) + ")");
    const perCrate = (set) => [...set].filter((id) => /^(check|check-features|clippy|doc|test:rust|test:rust-serial|cargo-package-list|changelog-version):(foo|bar)(:|$)/.test(id)).sort();
    assert.deepEqual(perCrate(required), perCrate(planned), "per-crate ids agree (lib=" + withLib + ", " + JSON.stringify(crateFeatures) + ")");
    assert.equal(required.includes("doc:foo"), withLib);
  }
});

test("requiredScanProblems: a missing, failed or deferred required scan is a problem; extra scans are fine", () => {
  const required = ["a", "b"];
  assert.deepEqual(requiredScanProblems([{ id: "a", status: "pass" }, { id: "b", status: "pass" }, { id: "extra", status: "pass" }, { id: "rustfmt:2021", status: "pass" }], required), []);
  assert.deepEqual(requiredScanProblems([{ id: "a", status: "pass" }, { id: "rustfmt:2021", status: "pass" }], required), ["required scan b is missing"]);
  assert.deepEqual(requiredScanProblems([{ id: "a", status: "pass" }, { id: "b", status: "deferred" }, { id: "rustfmt:2021", status: "pass" }], required), ["required scan b is deferred"]);
  assert.deepEqual(requiredScanProblems([{ id: "a", status: "pass" }, { id: "b", status: "pass" }], required), ["no passing rustfmt:* scan"]);
  assert.deepEqual(requiredScanProblems([], ["a"], []), ["required scan a is missing"]);
  assert.throws(() => requiredScanIds({ units: [], exists: () => true }), /non-empty/);
  assert.throws(() => requiredScanIds({ units: ["a"] }), /exists/);
});

// ---- several Cargo workspaces and a root npm package (rightkit-gate adoption survey, gaps 3 and 4) ----------------------------

const lockOf = (...pkgs) => parseLock(pkgs.map(([name, deps = []]) => `[[package]]\nname = "${name}"\nversion = "1.0.0"\n${deps.length ? `dependencies = [\n${deps.map((d) => ` "${d}",`).join("\n")}\n]\n` : ""}`).join("\n"));
const multiFiles = {
  "crates/core/Cargo.toml": manifest, "crates/core/src/lib.rs": "", "Cargo.lock": "version = 4\n",
  "hub/src-tauri/Cargo.toml": manifest, "hub/src-tauri/src/lib.rs": "", "hub/src-tauri/Cargo.lock": "version = 4\n",
  "engine/eng/Cargo.toml": manifest, "engine/eng/src/lib.rs": "", "engine/eng-cli/Cargo.toml": manifest, "engine/eng-cli/src/lib.rs": "", "engine/Cargo.lock": "version = 4\n",
  "engine/deny.toml": "[advisories]\nignore = []\n",
};
const multiUnits = [
  { name: "core", crate: "core", dir: "crates/core", cargoDir: "." },
  { name: "hub/src-tauri:app", crate: "app", dir: "hub/src-tauri", cargoDir: "hub/src-tauri" },
  { name: "engine:eng", crate: "eng", dir: "engine/eng", cargoDir: "engine" },
  { name: "engine:eng-cli", crate: "eng-cli", dir: "engine/eng-cli", cargoDir: "engine" },
];
const multi = (changed, opts = {}) => planFor(changed, multiFiles, { rustUnits: multiUnits, npmUnits: [], ...opts }).plan;

test("workspaces: a unit of a nested workspace runs in that workspace with its crate name, and only its own workspace's scans are planned", () => {
  const p = multi(["hub/src-tauri/src/lib.rs"]);
  const clippy = scanOf(p, "clippy:hub/src-tauri:app");
  assert.ok(clippy, ids(p).join(","));
  assert.equal(clippy.cwd, "hub/src-tauri");
  assert.deepEqual(withoutReleaseOutput(clippy.args).slice(0, 6), ["cargo", "clippy", "--keep-going", "-p", "app", "--no-deps"], "-p takes the crate, not the unit name");
  for (const id of ["doc:hub/src-tauri:app", "test:rust:hub/src-tauri:app", "cargo-metadata:hub/src-tauri"]) {
    const s = scanOf(p, id); assert.ok(s, id); assert.equal(s.cwd, "hub/src-tauri", id);
  }
  assert.equal(scanOf(p, "check-features:hub/src-tauri:app:0"), undefined, "no declared feature, no second all-features compile");
  assert.ok(!ids(p).some((i) => /clippy:core|engine/.test(i)), "no unit of another workspace");
  assert.ok(!ids(p).includes("cargo-metadata"), "the root workspace's metadata is not planned for a change below it");
  for (const s of p.scans) assert.equal(scanClassOf(s.id), s.class, s.id);
  assert.equal(new Set(ids(p)).size, ids(p).length);
  // A root-workspace unit keeps its plain name and no cwd.
  const root = multi(["crates/core/src/lib.rs"]);
  assert.equal(scanOf(root, "clippy:core").cwd, undefined);
  assert.ok(scanOf(root, "cargo-metadata") && !ids(root).some((i) => i.startsWith("cargo-metadata:")));
});

test("workspaces: feature sets are keyed by <cargoDir>:<crate> or by the plain crate name, the qualified name first", () => {
  const sets = (crateFeatures) => scanOf(multi(["hub/src-tauri/src/lib.rs"], { crateFeatures }), "clippy:hub/src-tauri:app:0")?.args ?? [];
  assert.ok(sets({ "hub/src-tauri:app": { featureSets: [["--features", "x"], []] } }).includes("x"));
  assert.ok(sets({ app: { featureSets: [["--features", "y"], []] } }).includes("y"));
  assert.ok(sets({ app: { featureSets: [["--features", "y"], []] }, "hub/src-tauri:app": { featureSets: [["--features", "z"], []] } }).includes("z"), "the qualified key wins");
  const serial = scanOf(multi(["hub/src-tauri/src/lib.rs"], { crateFeatures: { "hub/src-tauri:app": { featureSets: [["--features", "x"], []], alsoSerial: true } } }), "test:rust-serial:hub/src-tauri:app:0");
  assert.deepEqual(serial.args.slice(-3), ["--no-fail-fast", "--", "--test-threads=1"]);
});

test("workspaces: a workspace-wide change reaches only its own workspace, narrowed by rustScope by unit name; deny and audit run there", () => {
  const p = multi(["engine/Cargo.lock"]);
  assert.deepEqual(ids(p).filter((i) => i.startsWith("clippy:")), ["clippy:engine:eng", "clippy:engine:eng-cli"]);
  assert.deepEqual(["cargo-deny:engine", "cargo-audit:engine", "cargo-metadata:engine"].map((i) => scanOf(p, i)?.cwd), ["engine", "engine", "engine"]);
  assert.ok(!ids(p).some((i) => /^cargo-(deny|audit|metadata)$/.test(i)), "the root workspace's own scans are not planned");
  const narrowed = multi(["engine/Cargo.lock"], { rustScope: new Set(["engine:eng-cli"]) });
  assert.deepEqual(ids(narrowed).filter((i) => i.startsWith("clippy:")), ["clippy:engine:eng-cli"]);
  // A root Cargo.lock is not engine's or the hub's; deny.toml of one workspace stays in that workspace.
  assert.ok(!ids(multi(["Cargo.lock"])).some((i) => i.startsWith("clippy:engine") || i.includes("hub/src-tauri")));
  const deny = ids(multi(["engine/deny.toml"])).filter((i) => i.startsWith("cargo-"));
  assert.deepEqual(deny, ["cargo-metadata:engine", "cargo-deny:engine", "cargo-audit:engine"]);
});

// ---- one Cargo workspace and lock per crate (rightkit#1285) -----------------------------------------------------------------

import { crateWorkspaces, pathDependencies, reverseDependents } from "./crate-workspaces.mjs";
import { SHARED_RUST_SCOPE_FILE } from "./deterministic-scans.mjs";

// db <- lic <- asr (path dependencies), typeset patches vendor/citationberg, other is unrelated; pdf path-depends on typeset.
const CRATE_DEPS = { "rightkit-db": [], "rightkit-license": ["rightkit-db"], "rightkit-asr": ["rightkit-license"], "rightkit-other": [], "rightkit-typeset": [], "rightkit-pdf": ["rightkit-typeset"] };
const crateManifest = (name, deps) => `[package]\nname = "${name}"\nversion = "1.0.0"\nlicense = "MIT"\n\n[workspace]\n\n[dependencies]\n${deps.map((d) => `${d} = { path = "../${d}" }\n`).join("")}`
  + (name === "rightkit-typeset" ? '\n[patch.crates-io]\ncitationberg = { path = "../../vendor/citationberg" }\n' : "");
const perCrateFiles = (extra = {}) => ({
  ...Object.fromEntries(Object.entries(CRATE_DEPS).flatMap(([name, deps]) => [
    [`crates/${name}/Cargo.toml`, crateManifest(name, deps)], [`crates/${name}/src/lib.rs`, ""], [`crates/${name}/Cargo.lock`, "version = 4\n"],
    [`crates/${name}/deny.toml`, "[advisories]\nignore = []\n"],
  ])),
  "vendor/citationberg/Cargo.toml": '[package]\nname = "citationberg"\nversion = "0.1.0"\n', "vendor/citationberg/src/lib.rs": "",
  "vendor/upstream-files.json": "{}", "docs/GATE-CONTRACT.md": "x", "ci/gate.config.json": "{}", "ci/rk-pipeline.json": "{}",
  "packages/release/bin/rightkit-gate.mjs": "", "packages/release/deterministic-scans.mjs": "",
  ...extra,
});
const perCrateUnits = Object.keys(CRATE_DEPS).map((name) => ({ name, crate: name, dir: `crates/${name}`, cargoDir: `crates/${name}` }));
// The same helper the gate uses, over the manifests above.
const perCrateReach = (t, files) => {
  const root = realpathTmp(t, "rk-percrate-");
  for (const [f, text] of Object.entries(files)) { mkdirSync(path.dirname(path.join(root, f)), { recursive: true }); writeFileSync(path.join(root, f), text); }
  const deps = pathDependencies(root, {}, crateWorkspaces(root));
  return (names) => reverseDependents([...names], deps);
};
const perCrate = (t, changed, opts = {}) => {
  const files = perCrateFiles();
  const fs = fakeFs(files, files);
  return planScans({ changed, contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", rustUnits: perCrateUnits, npmUnits: [], crateDependents: perCrateReach(t, files), externalInputs: { "vendor/citationberg": ["rightkit-typeset"] }, ...opts });
};
const dependentsOf = (plan) => ids(plan).filter((i) => i.startsWith("check-dependent:")).sort();

test("per-crate workspaces: a change in rightkit-db selects db and its reverse dependents only, across workspaces", (t) => {
  const p = perCrate(t, ["crates/rightkit-db/src/lib.rs"]);
  assert.deepEqual(ids(p).filter((i) => i.startsWith("clippy:")), ["clippy:rightkit-db"], "plain unit name, unsuffixed id");
  assert.equal(scanOf(p, "clippy:rightkit-db").cwd, "crates/rightkit-db", "its own workspace is the cwd");
  assert.deepEqual(dependentsOf(p), ["check-dependent:rightkit-asr", "check-dependent:rightkit-license"], "transitive dependents, none of the unrelated crates");
  assert.equal(scanOf(p, "check-dependent:rightkit-asr").cwd, "crates/rightkit-asr", "a dependent is checked in its own workspace");
  assert.ok(!ids(p).some((i) => /rightkit-(other|typeset|pdf)/.test(i)), ids(p).join(","));
});

test("per-crate workspaces: a change in an unrelated crate does not select db or its dependents", (t) => {
  const p = perCrate(t, ["crates/rightkit-other/src/lib.rs"]);
  assert.ok(ids(p).includes("clippy:rightkit-other"));
  assert.deepEqual(dependentsOf(p), []);
  assert.ok(!ids(p).some((i) => /rightkit-(db|license|asr|typeset|pdf)/.test(i)), ids(p).join(","));
  // A dependent is not a dependency: a change in the top of a chain selects nothing below it.
  assert.deepEqual(dependentsOf(perCrate(t, ["crates/rightkit-asr/src/lib.rs"])), []);
});

test("per-crate workspaces: a crate's own manifest or Cargo.lock selects that crate and its dependents, and runs only its own deny, audit and metadata", (t) => {
  for (const file of ["crates/rightkit-db/Cargo.lock", "crates/rightkit-db/Cargo.toml"]) {
    const p = perCrate(t, [file]);
    assert.ok(ids(p).includes("clippy:rightkit-db"), file);
    assert.deepEqual(dependentsOf(p), ["check-dependent:rightkit-asr", "check-dependent:rightkit-license"], file);
    assert.deepEqual(ids(p).filter((i) => /^cargo-(deny|audit|metadata)/.test(i)), ["cargo-metadata:rightkit-db", "cargo-deny:rightkit-db", "cargo-audit:rightkit-db"], `${file}: unsuffixed by the directory, labelled by the crate`);
    for (const id of ["cargo-deny:rightkit-db", "cargo-audit:rightkit-db", "cargo-metadata:rightkit-db"]) assert.equal(scanOf(p, id).cwd, "crates/rightkit-db", id);
  }
  // Another crate's lock moves nothing of db's.
  assert.ok(!ids(perCrate(t, ["crates/rightkit-other/Cargo.lock"])).some((i) => /rightkit-(db|license|asr)/.test(i)));
});

test("per-crate workspaces: a file under vendor/citationberg selects rightkit-typeset and its dependents; another vendored file or a doc selects none", (t) => {
  const p = perCrate(t, ["vendor/citationberg/src/lib.rs"]);
  assert.ok(ids(p).includes("clippy:rightkit-typeset"), ids(p).join(","));
  assert.deepEqual(dependentsOf(p), ["check-dependent:rightkit-pdf"]);
  assert.ok(!ids(p).some((i) => /rightkit-(db|license|asr|other)/.test(i)));
  assert.ok(!ids(perCrate(t, ["vendor/upstream-files.json"], {})).some((i) => /^clippy:/.test(i)), "a vendored file no crate patches in reaches no crate");
  assert.ok(!ids(perCrate(t, ["docs/GATE-CONTRACT.md"])).some((i) => /^(clippy|check-dependent):/.test(i)), "a file outside every crate selects none");
});

test("per-crate workspaces: a genuinely shared input selects every crate; no other file outside a crate does", (t) => {
  for (const f of ["ci/gate.config.json", "ci/rk-pipeline.json", "packages/release/bin/rightkit-gate.mjs", "packages/release/deterministic-scans.mjs"]) {
    assert.ok(SHARED_RUST_SCOPE_FILE.test(f), f);
    const p = perCrate(t, [f]);
    assert.deepEqual(ids(p).filter((i) => i.startsWith("clippy:")).sort(), Object.keys(CRATE_DEPS).map((n) => `clippy:${n}`).sort(), f);
  }
  assert.ok(!SHARED_RUST_SCOPE_FILE.test("packages/release/foo.mjs") && !SHARED_RUST_SCOPE_FILE.test("ci/other.json"));
});

test("per-crate workspaces: a repository toolchain file that exists reaches every crate workspace", (t) => {
  const files = perCrateFiles({ "rust-toolchain.toml": "[toolchain]\n" });
  const fs = fakeFs(files, files);
  const p = planScans({ changed: ["rust-toolchain.toml"], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", rustUnits: perCrateUnits, npmUnits: [], crateDependents: perCrateReach(t, files) });
  assert.equal(ids(p).filter((i) => i.startsWith("clippy:")).length, Object.keys(CRATE_DEPS).length);
});

test("per-crate workspaces: advisory ledgers are planned per crate workspace that ignores an advisory, never at the repository root", (t) => {
  const ignoring = { "crates/rightkit-pdf/deny.toml": '[advisories]\nignore = [{ id = "RUSTSEC-2026-0192", reason = "r" }]\n', "crates/rightkit-pdf/.cargo/audit.toml": '[advisories]\nignore = ["RUSTSEC-2026-0192"]\n', "crates/rightkit-pdf/.rightkit/advisory-exceptions.json": JSON.stringify({ schema: 1, exceptions: [] }) };
  const files = perCrateFiles(ignoring);
  const fs = fakeFs(files, files);
  const p = planScans({ changed: ["crates/rightkit-other/src/lib.rs"], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", rustUnits: perCrateUnits, npmUnits: [], crateDependents: perCrateReach(t, files) });
  const ledgers = p.scans.filter((s) => s.id.startsWith("advisory-exceptions"));
  assert.deepEqual(ledgers.map((s) => s.id), ["advisory-exceptions:rightkit-pdf"], "only the crate that ignores one, labelled by the crate");
  assert.equal(ledgers[0].dir, "crates/rightkit-pdf");
  assert.equal(ledgers[0].exceptionsFile, ".rightkit/advisory-exceptions.json");
  assert.ok(!ids(p).includes("advisory-exceptions"), "no repository-level ledger scan");
  // deny and audit read the crate's own deny.toml from its own workspace.
  const deny = scanOf(planScans({ changed: ["crates/rightkit-pdf/deny.toml"], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", rustUnits: perCrateUnits, npmUnits: [] }), "cargo-deny:rightkit-pdf");
  assert.equal(deny.cwd, "crates/rightkit-pdf");
});

test("per-crate workspaces: requiredScanIds asks for each crate's own metadata, deny, audit and ledger, with plain crate names", () => {
  const exists = (f) => /^crates\/rightkit-(db|pdf)\/(Cargo\.lock|src\/lib\.rs)$/.test(f) || f === "crates/rightkit-pdf/.rightkit/advisory-exceptions.json";
  const required = requiredScanIds({ units: ["rightkit-db", "rightkit-pdf"], exists });
  for (const id of ["cargo-metadata:rightkit-db", "cargo-deny:rightkit-db", "cargo-audit:rightkit-pdf", "advisory-exceptions:rightkit-pdf", "clippy:rightkit-db"]) assert.ok(required.includes(id), id);
  assert.ok(!required.includes("advisory-exceptions:rightkit-db") && !required.includes("advisory-exceptions"), "a crate without a ledger and the repository need none");
  for (const id of ["cargo-metadata", "cargo-deny", "cargo-audit"]) assert.ok(!required.includes(id), `${id} is per crate`);
  // One root workspace keeps the unsuffixed ids.
  const root = requiredScanIds({ units: ["rightkit-db"], exists: (f) => f === "ci/advisory-exceptions.json" });
  for (const id of ["cargo-metadata", "cargo-deny", "cargo-audit", "advisory-exceptions"]) assert.ok(root.includes(id), id);
});

// ---- fix6: Rust configuration of ANY ancestor directory reaches every workspace below it ------------------------------------

const nestedFiles = {
  "crates/core/Cargo.toml": manifest, "crates/core/src/lib.rs": "", "Cargo.lock": "version = 4\n",
  "apps/foo/Cargo.toml": manifest, "apps/foo/src/lib.rs": "", "apps/foo/Cargo.lock": "version = 4\n",
  "apps/bar/Cargo.toml": manifest, "apps/bar/src/lib.rs": "", "apps/bar/Cargo.lock": "version = 4\n",
  "other/baz/Cargo.toml": manifest, "other/baz/src/lib.rs": "", "other/baz/Cargo.lock": "version = 4\n",
  ".cargo/config.toml": "[build]\n", "apps/.cargo/config.toml": "[build]\n", "apps/foo/.cargo/config.toml": "[build]\n", "docs/.cargo/config.toml": "[build]\n",
  "rust-toolchain.toml": "[toolchain]\n", "clippy.toml": "msrv = \"1.81\"\n", "rustfmt.toml": "edition = \"2021\"\n", "deny.toml": "[advisories]\n", "apps/deny.toml": "[advisories]\n", "apps/clippy.toml": "msrv = \"1.81\"\n",
};
const nestedUnits = [
  { name: "core", crate: "core", dir: "crates/core", cargoDir: "." },
  { name: "apps/foo:foo", crate: "foo", dir: "apps/foo", cargoDir: "apps/foo" },
  { name: "apps/bar:bar", crate: "bar", dir: "apps/bar", cargoDir: "apps/bar" },
  { name: "other/baz:baz", crate: "baz", dir: "other/baz", cargoDir: "other/baz" },
];
const nested = (changed, opts = {}) => planFor(changed, nestedFiles, { rustUnits: nestedUnits, npmUnits: [], ...opts }).plan;
const compiled = (plan) => ids(plan).filter((i) => i.startsWith("clippy:")).sort();

test("workspaces: Rust configuration at any ancestor of a workspace puts its whole crate set in scope (the repository .cargo reproduction)", () => {
  const everything = ["clippy:apps/bar:bar", "clippy:apps/foo:foo", "clippy:core", "clippy:other/baz:baz"];
  // The review's reproduction: only the repository-level .cargo/config.toml changed; before the fix it planned toml-parse alone.
  const repo = nested([".cargo/config.toml"]);
  assert.deepEqual(compiled(repo), everything);
  for (const id of ["cargo-metadata", "cargo-metadata:apps/foo", "cargo-deny:apps/foo", "cargo-audit:apps/bar", "test:rust:apps/foo:foo", "test:rust:core"]) assert.ok(ids(repo).includes(id), id);
  // Every other root-level toolchain and tool configuration reaches every nested workspace as well.
  for (const file of ["rust-toolchain.toml", "clippy.toml", "rustfmt.toml"]) assert.deepEqual(compiled(nested([file])), everything, file);
  // cargo-deny reads deny.toml from ancestors too: every workspace below runs its deny, audit and metadata scans, with no compile scan.
  const deny = nested(["deny.toml"]);
  assert.deepEqual(compiled(deny), []);
  for (const id of ["cargo-deny", "cargo-deny:apps/foo", "cargo-deny:apps/bar", "cargo-deny:other/baz", "cargo-audit:apps/foo", "cargo-metadata:apps/bar"]) assert.ok(ids(deny).includes(id), id);
  assert.deepEqual(ids(nested(["apps/deny.toml"])).filter((i) => i.startsWith("cargo-deny")).sort(), ["cargo-deny:apps/bar", "cargo-deny:apps/foo"]);
  // An intermediate directory reaches its own descendants only.
  assert.deepEqual(compiled(nested(["apps/.cargo/config.toml"])), ["clippy:apps/bar:bar", "clippy:apps/foo:foo"], "apps/.cargo reaches apps/foo and apps/bar");
  assert.deepEqual(compiled(nested(["apps/clippy.toml"])), ["clippy:apps/bar:bar", "clippy:apps/foo:foo"]);
  assert.deepEqual(compiled(nested(["apps/foo/.cargo/config.toml"])), ["clippy:apps/foo:foo"], "a workspace's own .cargo reaches only that workspace");
  assert.deepEqual(compiled(nested(["docs/.cargo/config.toml"])), [], "a directory that is no ancestor of any workspace reaches none");
});

test("workspaces: ordinary source changes still plan only their own workspace", () => {
  assert.deepEqual(compiled(nested(["apps/foo/src/lib.rs"])), ["clippy:apps/foo:foo"], "an ordinary source change is unchanged");
  assert.deepEqual(compiled(nested(["README.md"])), []);
});

test("workspaces: reverse dependents come from each workspace's own lock, never across workspaces", () => {
  const rustLocks = { ".": lockOf(["core"]), engine: lockOf(["eng"], ["eng-cli", ["eng"]]), "hub/src-tauri": lockOf(["app"]) };
  const p = multi(["engine/eng/src/lib.rs"], { rustLocks });
  assert.deepEqual(ids(p).filter((i) => i.startsWith("check-dependent:")), ["check-dependent:engine:eng-cli"]);
  const dep = scanOf(p, "check-dependent:engine:eng-cli");
  assert.equal(dep.cwd, "engine"); assert.deepEqual(withoutReleaseOutput(dep.args).slice(0, 5), ["cargo", "check", "--keep-going", "-p", "eng-cli"]);
  // The root workspace's lock has an edge named like engine's; it is not engine's dependent edge.
  const clash = multi(["engine/eng/src/lib.rs"], { rustLocks: { ".": lockOf(["core", ["eng"]]), engine: lockOf(["eng"], ["eng-cli", ["eng"]]) } });
  assert.deepEqual(ids(clash).filter((i) => i.startsWith("check-dependent:")), ["check-dependent:engine:eng-cli"]);
  assert.deepEqual(ids(multi(["engine/eng/src/lib.rs"])).filter((i) => i.startsWith("check-dependent:")), [], "no lock for the workspace, none planned");
});

test("workspaces: a workspace directory or crate that is not a plain name is refused, never run", () => {
  const bad = planFor(["README.md"], { "README.md": "x" }, { rustUnits: [{ name: "x:a", crate: "a", dir: "x", cargoDir: "../x" }], npmUnits: [] }).plan;
  assert.ok(bad.scans.some((s) => s.id.startsWith("path-policy:") && /cargoDir/.test(s.detail)));
  assert.ok(!bad.scans.some((s) => s.tool === "rustright"));
  const evil = planFor(["x/src/lib.rs"], { "x/Cargo.toml": manifest, "x/src/lib.rs": "" }, { rustUnits: [{ name: "x:a b", crate: "a b", dir: "x", cargoDir: "x" }], npmUnits: [] }).plan;
  assert.ok(evil.scans.some((s) => s.id.startsWith("path-policy:") && /not a plain name/.test(s.detail)));
  assert.ok(!evil.scans.some((s) => s.args.includes("a b")));
  assert.throws(() => planFor(["README.md"], { "README.md": "x" }, { rustUnits: [{ name: "a", dir: "a", crate: 3 }] }), /string crate/);
  assert.throws(() => planFor(["README.md"], { "README.md": "x" }, { rustUnits: [{ name: "a", dir: "a", cargoDir: 3 }] }), /string cargoDir/);
});

test("workspaces: without a per-unit cargoDir the plan is the old single-workspace plan, ids unsuffixed", () => {
  const files = { "ws/core/Cargo.toml": manifest, "ws/core/src/lib.rs": "", "ws/Cargo.lock": "version = 4\n" };
  const p = planFor(["ws/Cargo.lock"], files, { rustUnits: [{ name: "a", dir: "ws/core" }], npmUnits: [], cargoDir: "ws" }).plan;
  assert.ok(ids(p).includes("cargo-metadata") && ids(p).includes("cargo-deny") && ids(p).includes("clippy:a"));
  for (const s of p.scans.filter((x) => x.tool === "rustright")) assert.equal(s.cwd, "ws", s.id);
});

test("root npm package: it is a unit like any other, but a file inside a nested Rust unit does not trigger it", () => {
  const files = { ...multiFiles, "package.json": '{"name":"app","license":"MIT","scripts":{"test":"x"}}', "tsconfig.json": "{}", "src/main.ts": "", "README.md": "x", "eslint.config.mjs": "" };
  const opts = { rustUnits: multiUnits, npmUnits: [{ name: "app", dir: "." }] };
  const p = planFor(["src/main.ts"], files, opts).plan;
  for (const id of ["tsc:app", "eslint:app", "test:npm:app", "license"]) assert.ok(ids(p).includes(id), id);
  assert.deepEqual(scanOf(p, "test:npm:app").args, ["--dir", ".", "run", "test"]);
  assert.equal(scanOf(p, "tsc:app").cwd, ".");
  const rustOnly = planFor(["hub/src-tauri/src/lib.rs"], files, opts).plan;
  assert.ok(!ids(rustOnly).some((i) => /^(tsc|eslint|test:npm):app$/.test(i)), "a Rust-only change does not run the root package");
  const wide = planFor(["package.json"], files, opts).plan;
  assert.ok(ids(wide).includes("tsc:app"), "a root pnpm file change puts the root package in scope");
  // Nested packages still win their own files.
  const nested = { ...files, "apps/web/package.json": '{"name":"web","license":"MIT"}', "apps/web/tsconfig.json": "{}", "apps/web/src/a.ts": "" };
  const both = planFor(["apps/web/src/a.ts", "src/main.ts"], nested, { rustUnits: [], npmUnits: [{ name: "app", dir: "." }, { name: "web", dir: "apps/web" }] }).plan;
  assert.ok(ids(both).includes("tsc:app") && ids(both).includes("tsc:web"));
});

test("every planned compile keeps going and every test run continues past a failed binary (rightkit#1293)", () => {
  assert.deepEqual(everyFailure(["clippy", "-p", "a", "--", "-D", "warnings"]), ["clippy", "--keep-going", "-p", "a", "--", "-D", "warnings"]);
  for (const sub of ["build", "check", "doc"]) assert.deepEqual(everyFailure([sub, "-p", "a"]), [sub, "--keep-going", "-p", "a"], sub);
  // Cargo 1.98's test and bench reject --keep-going: they take --no-fail-fast.
  assert.deepEqual(everyFailure(["test", "-p", "a", "--locked"]), ["test", "--no-fail-fast", "-p", "a", "--locked"]);
  assert.deepEqual(everyFailure(["bench", "-p", "a"]), ["bench", "--no-fail-fast", "-p", "a"]);
  assert.deepEqual(everyFailure(["test", "-p", "a", "--no-fail-fast"]), ["test", "-p", "a", "--no-fail-fast"], "never twice");
  assert.deepEqual(everyFailure(["test", "-p", "a", "--", "--no-fail-fast"]), ["test", "--no-fail-fast", "-p", "a", "--", "--no-fail-fast"], "flags after -- belong to the test binary");
  for (const sub of ["metadata", "deny", "audit", "fmt", "package", "publish"]) assert.deepEqual(everyFailure([sub, "x"]), [sub, "x"], sub);
});

test("lanes: class B scans of different components run concurrently; one component's scans never overlap (rightkit#1285)", async () => {
  const bar = { "crates/bar/Cargo.toml": 'edition = "2024"\nversion = "1.0.0"\nlicense = "MIT"\n', "crates/bar/CHANGELOG.md": "## 1.0.0\n- x\n", "crates/bar/src/lib.rs": "" };
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/bar/src/lib.rs"], bar);
  // Each crate is its own component: its class B scans run in its own directory.
  for (const scan of plan.scans) if (scan.class === "B") { const crate = /\bfoo\b/.test(scan.id) ? "foo" : /\bbar\b/.test(scan.id) ? "bar" : null; if (crate) scan.cwd = `crates/${crate}`; }
  const active = new Map(); let peak = 0; let samePeak = 0;
  const spawn = async (command, args, options) => {
    const key = String(options?.cwd ?? "");
    // Class B compiles only: the class A observations (version probes, metadata, deny, audit, the locked package list; GB-83 plans it at every tier) share no output directory.
    const builds = /(?:cargo|rustright)(?:\.exe)?$/.test(command) && ["check", "clippy", "rustdoc", "test"].includes((args ?? [])[1]);
    if (builds) {
      active.set(key, (active.get(key) ?? 0) + 1);
      samePeak = Math.max(samePeak, active.get(key)); peak = Math.max(peak, [...active.values()].reduce((a, b) => a + b, 0));
      await new Promise((r) => setTimeout(r, 15));
      active.set(key, active.get(key) - 1);
    }
    return fakeSpawn()(command, args);
  };
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), jobs: 2, testJobs: 2, classBJobs: 2 });
  assert.equal(result.ok, true, scanFailures(result).join("\n"));
  assert.equal(samePeak, 1, "one component's scans share its output directory and never overlap");
  assert.equal(peak, 2, "two components build at the same time");
  const serial = await (async () => { peak = 0; samePeak = 0; active.clear(); return runScans(plan, { ...deps({ ...fs, spawn }), jobs: 2, testJobs: 2 }); })();
  assert.equal(serial.ok, true);
  assert.equal(peak, 1, "without classBJobs class B stays one scan at a time");
});

// ---- rightkit#1367 step 2: the gate does not count builds on a broker host --------------------------------------------------------------------------------
{
  const { scheduleBrokerHostClassB, isBrokerCarriedScan } = scansModule;
  const pause = (ms) => new Promise((r) => setTimeout(r, ms));
  /** `components` components, each with a compile, a doc and a tests scan; `carried(scan)` says which the broker carries. */
  const fixture = (components, carried) => {
    const scans = []; const lanes = { compile: [], doc: [], tests: [], quiet: [] };
    for (let c = 0; c < components; c += 1) for (const lane of ["compile", "doc", "tests"]) { lanes[lane].push(scans.length); scans.push({ id: `${lane}:c${c}`, cwd: `crates/c${c}`, lane, carried: carried(lane, c) }); }
    return { scans, lanes };
  };
  const observe = () => {
    const events = []; let active = 0; let peak = 0; let localActive = 0; let localPeak = 0;
    return { events, peaks: () => ({ peak, localPeak }), run: (scans, ms) => async (i) => {
      const s = scans[i]; active += 1; peak = Math.max(peak, active); if (!s.carried) { localActive += 1; localPeak = Math.max(localPeak, localActive); }
      events.push(`start ${s.id}`); await pause(typeof ms === "function" ? ms(s) : ms); events.push(`end ${s.id}`);
      active -= 1; if (!s.carried) localActive -= 1;
    } };
  };

  test("broker host: every component's carried class B scans start at once, no count, no compile/doc/tests barrier across components", async () => {
    const { scans, lanes } = fixture(8, () => true);
    const o = observe();
    // Component c0's compile is slow: on a lane-wide barrier no other component's doc or tests scan could start before it ends.
    await scheduleBrokerHostClassB({ scans, lanes, localJobs: 1, carried: (s) => s.carried, run: o.run(scans, (s) => (s.id === "compile:c0" ? 120 : 10)) });
    assert.equal(o.peaks().peak, 8, "all 8 components in flight together (localJobs 1 does not bound carried scans)");
    assert.ok(o.events.indexOf("start tests:c3") < o.events.indexOf("end compile:c0"), "another component reached its tests while c0 still compiled: no lane wait");
    for (let c = 0; c < 8; c += 1) {
      const order = o.events.filter((e) => e.endsWith(`:c${c}`));
      assert.deepEqual(order, [`start compile:c${c}`, `end compile:c${c}`, `start doc:c${c}`, `end doc:c${c}`, `start tests:c${c}`, `end tests:c${c}`], `component c${c} keeps plan order and never overlaps itself`);
    }
  });

  test("broker host: scans the broker never sees (npm/node suites) keep the local limit; carried scans beside them stay uncapped", async () => {
    const { scans, lanes } = fixture(6, (lane, c) => c >= 3 || lane !== "tests"); // c0..c2's tests are local npm suites; every other scan is carried
    const o = observe();
    await scheduleBrokerHostClassB({ scans, lanes, localJobs: 2, carried: (s) => s.carried, run: o.run(scans, 15) });
    assert.equal(o.peaks().localPeak, 2, "local suites run two at a time, never more");
    assert.ok(o.peaks().peak > 2, "the carried scans were not held to the local limit");
    assert.equal(o.events.filter((e) => e.startsWith("start")).length, 18, "every scan ran");
    const all = fixture(5, () => false); const o2 = observe();
    await scheduleBrokerHostClassB({ scans: all.scans, lanes: all.lanes, localJobs: 3, carried: (s) => s.carried, run: o2.run(all.scans, 10) });
    assert.equal(o2.peaks().peak, 3, "with nothing carried the local limit is the whole bound");
  });

  test("broker host: every scan of every component's chain runs exactly once", async () => {
    const { scans, lanes } = fixture(3, () => true);
    const ran = [];
    await scheduleBrokerHostClassB({ scans, lanes, localJobs: 1, carried: () => true, run: async (i) => { ran.push(scans[i].id); await pause(2); } });
    assert.equal(ran.length, 9);
  });

  test("runScans on a broker host does not cap the broker-carried scans of different components; a direct host keeps classBJobs (rightkit#1367 step 2)", async () => {
    const bar = { "crates/bar/Cargo.toml": 'edition = "2024"\nversion = "1.0.0"\nlicense = "MIT"\n', "crates/bar/CHANGELOG.md": "## 1.0.0\n- x\n", "crates/bar/src/lib.rs": "" };
    const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/bar/src/lib.rs"], bar);
    for (const scan of plan.scans) if (scan.class === "B") { const crate = /\bfoo\b/.test(scan.id) ? "foo" : /\bbar\b/.test(scan.id) ? "bar" : null; if (crate) scan.cwd = `crates/${crate}`; }
    const peakOf = async (extra) => {
      const active = new Map(); let peak = 0;
      const spawn = async (command, args, options) => {
        const builds = /(?:cargo|rustright)(?:\.exe)?$/.test(command) && ["check", "clippy", "rustdoc", "test"].includes((args ?? [])[1]);
        const key = String(options?.cwd ?? "");
        if (builds) { active.set(key, (active.get(key) ?? 0) + 1); peak = Math.max(peak, [...active.values()].reduce((a, b) => a + b, 0)); await pause(15); active.set(key, active.get(key) - 1); }
        return fakeSpawn()(command, args);
      };
      const result = await runScans(plan, { ...deps({ ...fs, spawn }), jobs: 2, testJobs: 2, ...extra });
      assert.equal(result.ok, true, scanFailures(result).join("\n"));
      return peak;
    };
    // A broker host with no snapshot carrier still hands the scan's client call to the broker: those scans are carried, so no gate count bounds the two components.
    assert.equal(await peakOf({ brokerHost: true, classBJobs: 1 }), 2, "carried by the broker: the local limit does not apply to them");
    assert.equal(await peakOf({ brokerHost: true, classBJobs: 3 }), 2);
    assert.equal(await peakOf({ classBJobs: 1 }), 1, "a direct host keeps its cap");
  });

  test("isBrokerCarriedScan is the one test: a broker host's cargo/rustright scans (with or without the snapshot carrier), carried Swift (carrier only) and npm suites with a broker call; nothing on a direct host", () => {
    for (const tool of ["rustright", "cargo"]) {
      assert.equal(isBrokerCarriedScan({ tool, root: "cargoLive" }, { brokerHost: true }), true, `${tool} on a broker host with no snapshot: the client call is carried by the broker`);
      assert.equal(isBrokerCarriedScan({ tool, root: "cargoLive" }, { seam: true }), true, `${tool} with the snapshot carrier (which implies a broker host)`);
      assert.equal(isBrokerCarriedScan({ tool, root: "cargoLive" }, {}), false, `${tool} on a direct host`);
    }
    assert.equal(isBrokerCarriedScan({ tool: "swift" }, { seam: true, brokerHost: true }), true);
    assert.equal(isBrokerCarriedScan({ tool: "swift" }, { brokerHost: true }), false, "a Swift scan with no carrier is a local process");
    assert.equal(isBrokerCarriedScan({ tool: "pnpm", root: "content" }, { brokerHost: true, seam: true }), false, "an npm suite with no broker call is this host's process");
    assert.equal(isBrokerCarriedScan({ tool: "node" }, { brokerHost: true }), false);
    assert.equal(isBrokerCarriedScan({ tool: "pnpm", brokerCall: { command: "x" } }, { brokerHost: true }), true, "an npm suite whose script reaches the broker sends carried compiles");
    assert.equal(isBrokerCarriedScan({ tool: "pnpm", brokerCall: { command: "x" } }, {}), false, "...and is a local process on a direct host");
  });

  test("local suites chain by their own package directory, not the shared root chain: the local limit of 3 is 3, and a root scan never waits behind them", async () => {
    const dir = (n) => ({ id: `test:npm:p${n}`, class: "B", tool: "pnpm", args: ["--dir", `packages/p${n}`, "run", "test"], carried: false });
    const scans = [{ id: "check:rust:root", class: "B", tool: "rustright", carried: true }, ...[0, 1, 2, 3, 4, 5].map(dir), { id: "test:rust:root", class: "B", tool: "rustright", carried: true }];
    const lanes = { compile: [0], doc: [], tests: [1, 2, 3, 4, 5, 6, 7], quiet: [] };
    assert.equal(scansModule.classBChainKey(scans[1], false), "local:packages/p0");
    assert.equal(scansModule.classBChainKey({ id: "node:x", class: "B", tool: "node" }, false), "local:node:x", "no directory at all: its own chain, never the shared '.'");
    assert.equal(scansModule.classBChainKey(scans[0], true), ".", "a carried root scan keeps the root chain");
    const o = observe();
    await scheduleBrokerHostClassB({ scans, lanes, localJobs: 3, carried: (s) => s.carried, run: o.run(scans, (s) => (s.carried ? 5 : 40)) });
    assert.equal(o.peaks().localPeak, 3, "six local suites in six chains: exactly three at a time");
    assert.ok(o.events.indexOf("start test:rust:root") < o.events.indexOf("end test:npm:p0"), "the root scan's tests did not wait behind the local suites");
  });

  test("the carrier routes derive from isBrokerCarriedScan: a snapshot-carried compile and a carried Swift call only with the carrier on a broker host", () => {
    const viaSeam = (s, ctx) => isBrokerCarriedScan(s, ctx) && Boolean(ctx.seam) && s.root === "cargoLive" && (s.tool === "rustright" || s.tool === "cargo");
    const swiftBrokered = (s, ctx) => isBrokerCarriedScan(s, ctx) && s.tool === "swift" && Boolean(ctx.seam);
    assert.equal(viaSeam({ tool: "rustright", root: "cargoLive" }, { seam: true, brokerHost: true }), true);
    assert.equal(viaSeam({ tool: "rustright", root: "cargoLive" }, { brokerHost: true }), false, "no carrier: a plain client call");
    assert.equal(swiftBrokered({ tool: "swift" }, { seam: true, brokerHost: true }), true);
    assert.equal(swiftBrokered({ tool: "swift" }, {}), false);
  });
}

// ---- rightkit#1367 step 2: queue time is not run time (the broker's live state, injected) ----------------------------------------------------------------
{
  const pause = (ms) => new Promise((r) => setTimeout(r, ms));
  // The scan under test is clippy:foo (a class B rustright scan); the rest of the plan runs through the quick recording spawn, so class A still runs and class B is not blocked.
  const BROKER_CALL = (command, args) => /(?:cargo|rustright)(?:\.exe)?$/.test(command) && (args ?? [])[1] === "clippy";
  const onlyChecks = (plan, timeoutMs) => ({ ...plan, scans: plan.scans.map((s) => (s.id === "clippy:foo" ? { ...s, timeoutMs } : s)) });

  test("a carried scan's run limit does not tick while the broker holds it QUEUED, and runs again once it is admitted (the live status sequence is injected)", async () => {
    const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
    let state = "QUEUED"; let polls = 0; const cancels = [];
    const live = { state: async () => { polls += 1; return state; }, cancel: async (id) => { cancels.push(id); } };
    let aborted = false;
    const spawn = async (command, args, options) => {
      if (!BROKER_CALL(command, args)) return fakeSpawn()(command, args);
      // The client writes the request reference at submit, as the real client does (RUSTRIGHT_REQUEST_ID_FILE).
      writeFileSync(options.env.RUSTRIGHT_REQUEST_ID_FILE, JSON.stringify({ schema: "rustright.request-ref.v1", requestId: "req-queued", workspace: path.resolve("/ws") }));
      await new Promise((resolve) => options.signal.addEventListener("abort", () => { aborted = true; resolve(); }, { once: true }));
      return { status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true };
    };
    const running = runScans(onlyChecks(plan, 200), { ...deps({ ...fs, spawn }), brokerHost: true, brokerLive: live, brokerPollMs: 1, brokerCancelGraceMs: 5 });
    // Queued for 450 ms (more than twice the 200 ms limit, under the 800 ms ceiling) with reads going on: not stopped. Without the pause the limit would already have fired.
    const queuedSince = Date.now();
    while (Date.now() - queuedSince < 450 || polls < 3) await pause(5);
    assert.equal(aborted, false, "queued time is not charged to the scan");
    state = "RUNNING";
    const result = await running;
    const row = result.scans.find((r) => r.id === "clippy:foo");
    assert.equal(row.status, "fail"); assert.equal(row.code, "TIMEOUT");
    assert.match(row.detail, /run limit/);
    assert.match(row.detail, /waited in the broker's queue does not count/);
    assert.match(row.detail, /cancelled at the broker by id/);
    assert.ok(cancels.includes("req-queued"), "at the end of its run time the request is cancelled by id");
  });

  test("a carried scan whose status cannot be read is counted as running (fail closed): it times out, it is never immortal", async () => {
    const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
    const live = { state: async () => null, cancel: async () => {} };
    const spawn = async (command, args, options) => {
      if (!BROKER_CALL(command, args)) return fakeSpawn()(command, args);
      await new Promise((resolve) => options.signal.addEventListener("abort", resolve, { once: true }));
      return { status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true };
    };
    const result = await runScans(onlyChecks(plan, 25), { ...deps({ ...fs, spawn }), brokerHost: true, brokerLive: live, brokerPollMs: 1, brokerCancelGraceMs: 5 });
    assert.equal(result.scans.find((r) => r.id === "clippy:foo").code, "TIMEOUT");
  });

  test("a carried scan with no live reader keeps its own limit (the client carries it as its operation deadline) and is stopped at it", async () => {
    const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
    const spawn = async (command, args, options) => {
      if (!BROKER_CALL(command, args)) return fakeSpawn()(command, args);
      assert.equal(options.env.RUSTRIGHT_REQUEST_ID_FILE, undefined, "nothing asks the broker, so no request-reference file is named");
      await new Promise((resolve) => options.signal.addEventListener("abort", resolve, { once: true }));
      return { status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true };
    };
    const result = await runScans(onlyChecks(plan, 25), { ...deps({ ...fs, spawn }), brokerHost: true });
    assert.equal(result.scans.find((r) => r.id === "clippy:foo").code, "TIMEOUT");
  });

  test("B3: every UNWATCHED broker-carried scan hands its client its own limit as the operation deadline (a rustright call with no carrier); a watched one sends none; a user-set deadline stays", async () => {
    const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
    const seen = [];
    const spawn = async (command, args, options) => {
      if (!BROKER_CALL(command, args)) return fakeSpawn()(command, args);
      seen.push({ deadline: options.env.RUSTRIGHT_OPERATION_DEADLINE_MS, cancelWait: options.env.RUSTRIGHT_CANCEL_WAIT_MS });
      return fakeSpawn()(command, args);
    };
    // Unwatched (no reader): a long limit gives limit - 20 s; a short one half the limit.
    await runScans(onlyChecks(plan, 600_000), { ...deps({ ...fs, spawn }), brokerHost: true });
    await runScans(onlyChecks(plan, 25), { ...deps({ ...fs, spawn }), brokerHost: true });
    assert.deepEqual(seen.map((x) => x.deadline), ["580000", "12"], "RUSTRIGHT_OPERATION_DEADLINE_MS is the scan's own limit (before it, so the client cancels by id first)");
    assert.equal(seen[0].cancelWait, "15000");
    // Watched: no deadline (it would be absolute from the client's start and charge the queue time to the scan).
    seen.length = 0;
    await runScans(onlyChecks(plan, 600_000), { ...deps({ ...fs, spawn }), brokerHost: true, brokerLive: { state: async () => "RUNNING", cancel: async () => {} } });
    assert.equal(seen[0].deadline, undefined);
    // A user-set deadline is never replaced.
    seen.length = 0;
    await runScans(onlyChecks(plan, 600_000), { ...deps({ ...fs, spawn }), brokerHost: true, env: { ...deps({ ...fs }).env, RUSTRIGHT_OPERATION_DEADLINE_MS: "777" } });
    assert.equal(seen[0].deadline, "777");
  });

  test("B1: a watched scan the broker keeps QUEUED is stopped at its wall-clock ceiling (4 x its limit): cancelled by id, then the tree, and the TIMEOUT says it was hit while queued", async () => {
    const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
    const cancels = []; let heldMs = 0;
    const live = { state: async () => "QUEUED", cancel: async (id) => { cancels.push(id); } };
    const spawn = async (command, args, options) => {
      if (!BROKER_CALL(command, args)) return fakeSpawn()(command, args);
      writeFileSync(options.env.RUSTRIGHT_REQUEST_ID_FILE, JSON.stringify({ schema: "rustright.request-ref.v1", requestId: "req-wedged", workspace: path.resolve("/ws") }));
      const at = Date.now();
      await new Promise((resolve) => options.signal.addEventListener("abort", resolve, { once: true }));
      heldMs = Date.now() - at;
      return { status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true };
    };
    const result = await runScans(onlyChecks(plan, 40), { ...deps({ ...fs, spawn }), brokerHost: true, brokerLive: live, brokerPollMs: 1, brokerCancelGraceMs: 5 });
    const row = result.scans.find((r) => r.id === "clippy:foo");
    assert.equal(row.status, "fail"); assert.equal(row.code, "TIMEOUT");
    assert.match(row.detail, /wall-clock ceiling while it waited in the broker's queue/);
    assert.match(row.detail, /4 x its 0 s run limit|4 x its \d+ s run limit/);
    assert.match(row.detail, /not a count/);
    assert.match(row.detail, /cancelled at the broker by id/);
    assert.deepEqual([...new Set(cancels)], ["req-wedged"], "cancelled by id at the ceiling");
    // Well past its own 40 ms limit; the floor leaves room for timer jitter on a hosted runner (148 ms was seen against a 160 ms ceiling).
    assert.ok(heldMs >= 120, `the scan was held toward the ceiling (4 x 40 ms), not stopped at its own 40 ms limit (${heldMs} ms)`);
  });

  test("a watched scan leaves no timer of the gate's behind: the status poller, run clock, ceiling and kill grace are all cleared once the run resolves (normal end, run-limit stop and ceiling stop)", async () => {
    const timeouts = () => process.getActiveResourcesInfo().filter((r) => r === "Timeout").length;
    const { fs, plan } = planFor(["crates/foo/src/lib.rs"]);
    const before = timeouts();
    const live = { state: async () => "QUEUED", cancel: async () => {} };
    const hang = async (command, args, options) => {
      if (!BROKER_CALL(command, args)) return fakeSpawn()(command, args);
      writeFileSync(options.env.RUSTRIGHT_REQUEST_ID_FILE, JSON.stringify({ schema: "rustright.request-ref.v1", requestId: "req-t", workspace: path.resolve("/ws") }));
      await new Promise((resolve) => options.signal.addEventListener("abort", resolve, { once: true }));
      return { status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true };
    };
    // Ended by its own ceiling (queued throughout), then by a normal exit (the default fake spawn), both with the real poller.
    await runScans(onlyChecks(plan, 30), { ...deps({ ...fs, spawn: hang }), brokerHost: true, brokerLive: live, brokerPollMs: 1000, brokerCancelGraceMs: 20 });
    await runScans(onlyChecks(plan, 600_000), { ...deps({ ...fs }), brokerHost: true, brokerLive: live, brokerPollMs: 1000 });
    await pause(50);
    assert.ok(timeouts() <= before, `no gate timer outlives its run (${before} before, ${timeouts()} after)`);
  });

  test("S6: a broker host that sets no classBJobs (local-qualify) still bounds the local npm suites at LOCAL_CLASS_B_JOBS, never at 1", async () => {
    const units = [0, 1, 2, 3, 4].map((n) => ({ name: `p${n}`, dir: `packages/p${n}` }));
    const files = Object.fromEntries(units.flatMap((u) => [[`${u.dir}/package.json`, '{"name":"x","license":"MIT","scripts":{"test":"x"}}'], [`${u.dir}/src/a.ts`, ""]]));
    const { fs, plan } = planFor(units.map((u) => `${u.dir}/src/a.ts`), files, { rustUnits: [], npmUnits: units });
    const suites = plan.scans.filter((x) => x.class === "B" && /^test:npm:/.test(x.id));
    assert.equal(suites.length, 5, plan.scans.map((x) => x.id).join(" "));
    const peakOf = async (extra) => {
      let active = 0; let peak = 0;
      const spawn = async (command, args, options) => {
        if (!(args ?? []).includes("test") || !(args ?? []).includes("--dir")) return fakeSpawn()(command, args);
        active += 1; peak = Math.max(peak, active); await pause(20); active -= 1;
        return fakeSpawn()(command, args);
      };
      await runScans(plan, { ...deps({ ...fs, spawn }), jobs: 2, testJobs: 2, ...extra });
      return peak;
    };
    assert.equal(await peakOf({ brokerHost: true }), scansModule.LOCAL_CLASS_B_JOBS, "no classBJobs on a broker host: the local limit, not 1");
    assert.equal(await peakOf({ brokerHost: true, classBJobs: 1 }), 1, "an explicit limit still wins");
  });

  test("S2: an npm/node suite with a broker call is scheduled under the LOCAL limit (its runner is local); cargo/rustright and carried Swift are the broker's", () => {
    const ctx = { brokerHost: true, snapshotBroker: { handle: "h" } };
    assert.equal(scansModule.isBrokerScheduledScan({ tool: "rustright" }, ctx), true);
    assert.equal(scansModule.isBrokerScheduledScan({ tool: "cargo" }, ctx), true);
    assert.equal(scansModule.isBrokerScheduledScan({ tool: "swift" }, ctx), true);
    assert.equal(scansModule.isBrokerScheduledScan({ tool: "pnpm", brokerCall: { command: "x" } }, ctx), false, "a suite whose runner is a local process holds a local slot");
    assert.equal(scansModule.isBrokerCarriedScan({ tool: "pnpm", brokerCall: { command: "x" } }, ctx), true, "its broker calls are still carried (and watched)");
    assert.equal(scansModule.isBrokerScheduledScan({ tool: "rustright" }, {}), false);
    assert.equal(scansModule.LOCAL_CLASS_B_JOBS, 3);
  });
}

test("lanes: class B tests run one at a time after compile; quiet scans run last under the lease", async () => {
  const bar = { "crates/bar/Cargo.toml": 'edition = "2024"\nversion = "1.0.0"\nlicense = "MIT"\n', "crates/bar/CHANGELOG.md": "## 1.0.0\n- x\n", "crates/bar/src/lib.rs": "" };
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/bar/src/lib.rs"], bar, { crateFeatures: { foo: { quietTests: true } } });
  assert.equal(plan.scans.find((s) => s.id === "test:rust:foo").quiet, true);
  assert.equal(plan.scans.find((s) => s.id === "test:rust:bar").quiet, undefined);
  assert.equal(laneOf({ id: "test:rust:foo", quiet: true }), "quiet");
  assert.equal(laneOf({ id: "test:rust:bar" }), "tests");
  assert.equal(laneOf({ id: "tsc:x" }), "tests");
  const seen = []; let running = 0; let peakTests = 0; let runningBuilds = 0; let peakBuilds = 0; let observedBuilds = 0;
  const spawn = async (command, args, options) => {
    const id = args.join(" ");
    const builds = /(?:cargo|rustright)(?:\.exe)?$/.test(command) && /^(?:cargo )?(?:check|clippy|rustdoc|test)(?: |$)/.test(id);
    if (builds) { runningBuilds += 1; observedBuilds += 1; peakBuilds = Math.max(peakBuilds, runningBuilds); }
    if (/ test /.test(id)) {
      running += 1; peakTests = Math.max(peakTests, running);
      await new Promise((r) => setTimeout(r, 15));
      running -= 1;
    } else if (builds) await new Promise((r) => setTimeout(r, 15));
    if (builds) runningBuilds -= 1;
    seen.push({ id, lease: options?.env?.RUSTRIGHT_QUIET_LEASE ?? null });
    return fakeSpawn()(command, args);
  };
  const events = [];
  const asked = [];
  const quietLane = { acquire: async (want) => { asked.push(want?.ttlMs); events.push("acquire"); return { id: "q-1", env: { RUSTRIGHT_QUIET_LEASE: "q-1" } }; }, release: async (id) => events.push(`release ${id}`) };
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), jobs: 2, testJobs: 2, quietLane });
  assert.equal(result.ok, true, scanFailures(result).join("\n"));
  const tests = seen.filter((s) => / test /.test(s.id));
  assert.ok(tests.length >= 2);
  assert.equal(peakTests, 1, "tests can compile and must never overlap in one checkout");
  assert.ok(observedBuilds >= 2, "the fixture must exercise multiple build commands");
  assert.equal(peakBuilds, 1, "compile, documentation and test commands must not overlap");
  assert.equal(tests.at(-1).id.includes("-p foo"), true, "the quiet crate's tests are the last scans");
  assert.equal(tests.at(-1).lease, "q-1", "quiet scans carry the lease id");
  assert.ok(tests.filter((t) => t.id.includes("-p bar")).every((t) => t.lease === null), "other tests never see the lease");
  const quietCount = plan.scans.filter((x) => x.quiet).length;
  assert.deepEqual(events, Array.from({ length: quietCount }, () => ["acquire", "release q-1"]).flat(), "one lease per quiet suite, released after it");
  assert.ok(asked.every((t) => t === 30 * 60_000), "each lease asks for the broker's 30 min ceiling, never more");
  assert.ok(seen.filter((x) => x.lease === "q-1").length === quietCount, "each quiet suite ran under a lease");
  const firstTestAt = seen.findIndex((s) => / test /.test(s.id));
  assert.ok(seen.slice(0, firstTestAt).every((s) => !/ test /.test(s.id)) && seen.slice(0, firstTestAt).some((s) => /clippy|check/.test(s.id)), "compile scans finish before any test starts");
  // No quietLane, or an acquire that throws: the lane still runs, without the env.
  seen.length = 0;
  const bare = await runScans(plan, { ...deps({ ...fs, spawn }), jobs: 2, quietLane: { acquire: async () => { throw new Error("broker down"); }, release: async () => assert.fail("nothing to release") } });
  assert.equal(bare.ok, true);
  assert.ok(seen.filter((s) => / test /.test(s.id)).every((s) => s.lease === null));
  // A managed host under full class A requires the lease: without it the quiet suites are refused and never run.
  seen.length = 0;
  const leaseless = await runScans(plan, { ...deps({ ...fs, spawn }), jobs: 2, requireQuietLease: true, quietLane: { acquire: async () => null } });
  assert.equal(leaseless.ok, false);
  assert.ok(!seen.some((s) => / test /.test(s.id) && s.id.includes("-p foo")), "no quiet test ran without the lease");
  assert.ok(leaseless.scans.filter((r) => r.code === "QUIET_LEASE_UNAVAILABLE").length >= 1);
});

test("a quiet class B suite is refused without a lease", async () => {
  const pkg = { "package.json": '{"name":"app","license":"MIT","scripts":{"test":"node --test"}}', "src/a.ts": "" };
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml", "src/a.ts"], pkg, { npmUnits: [{ name: "app", dir: "." }], packageFeatures: { app: { quietTests: true } } });
  const quiet = plan.scans.filter((s) => s.class === "B" && s.quiet);
  assert.ok(quiet.some((s) => s.id === "test:npm:app"), "the npm test is a quiet class B scan");
  assert.ok(!plan.scans.some((s) => s.class === "A" && s.quiet), "test scripts do not run in class A");
  const spawned = [];
  const spawn = async (command, args) => { spawned.push(args.join(" ")); return fakeSpawn()(command, args); };
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), requireQuietLease: true, quietLane: { acquire: async () => null } });
  assert.equal(result.ok, false);
  assert.ok(result.scans.some((row) => row.id === "test:npm:app" && row.code === "QUIET_LEASE_UNAVAILABLE"));
  assert.ok(!spawned.some((a) => /--dir \. run test/.test(a)), `the quiet test never ran without a lease: ${spawned.join(" | ")}`);
});

test("quietTests: 'ci' leaves the quiet crates' test scans to the CI shards with a note naming them; 'local' (default) plans them for the quiet lane", () => {
  const bar = { "crates/bar/Cargo.toml": 'edition = "2024"\nversion = "1.0.0"\nlicense = "MIT"\n', "crates/bar/CHANGELOG.md": "## 1.0.0\n- x\n", "crates/bar/src/lib.rs": "" };
  const features = { foo: { quietTests: true, alsoSerial: true } };
  const local = planFor(["crates/foo/src/lib.rs", "crates/bar/src/lib.rs"], bar, { crateFeatures: features }).plan;
  assert.ok(ids(local).includes("test:rust:foo") && ids(local).includes("test:rust-serial:foo") && ids(local).includes("test:rust:bar"));
  const ci = planFor(["crates/foo/src/lib.rs", "crates/bar/src/lib.rs"], bar, { crateFeatures: features, quietTests: "ci" }).plan;
  assert.ok(!ids(ci).includes("test:rust:foo") && !ids(ci).includes("test:rust-serial:foo"), "foo's tests are not planned locally");
  assert.ok(ids(ci).includes("test:rust:bar") && ids(ci).includes("clippy:foo"), "bar's tests and foo's compile scans still are");
  assert.ok(ci.notes.some((n) => /2 quiet test scan\(s\) left to the CI shards.*test:rust:foo.*test:rust-serial:foo/.test(n)), ci.notes.join("\n"));
  assert.equal(ci.scans.filter((s) => s.quiet).length, 0);
  // npm packages: `npm.<unit>.quietTests` defers the package's test row the same way; its tsc/eslint rows stay.
  const pkg = { ...bar, "packages/p/package.json": '{"license":"MIT","scripts":{"test":"x"}}', "packages/p/tsconfig.json": "{}", "packages/q/package.json": '{"license":"MIT","scripts":{"test":"x"}}' };
  const changedPkgs = ["crates/bar/src/lib.rs", "packages/p/package.json", "packages/q/package.json"];
  const npmCi = planFor(changedPkgs, pkg, { packageFeatures: { p: { quietTests: true } }, quietTests: "ci" }).plan;
  assert.ok(!ids(npmCi).includes("test:npm:p") && ids(npmCi).includes("tsc:p") && ids(npmCi).includes("test:npm:q"), ids(npmCi).join(" "));
  assert.ok(npmCi.notes.some((n) => /1 quiet test scan\(s\) left to the CI shards.*test:npm:p/.test(n)), npmCi.notes.join("\n"));
  const npmLocal = planFor(changedPkgs, pkg, { packageFeatures: { p: { quietTests: true } } }).plan;
  assert.deepEqual(npmLocal.scans.filter((s) => s.quiet).map((s) => s.id), ["test:npm:p"]);
});

test("suite-api: planned only when a contract input changes; the checked-in projections pass and a one-byte drift fails", async () => {
  const REAL = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
  const read = (p) => readFileSync(p, "utf8");
  const realFs = { exists: existsSync, readFile: read, readdir: readdirSync, realpath: (p) => p };
  const planFor = (changed) => planScans({ changed, contentRoot: REAL, liveRoot: REAL, ...realFs, platform: "darwin", includeTests: false });
  const suiteScan = (plan) => plan.scans.find((s) => s.id === "suite-api");
  assert.equal(scanClassOf("suite-api"), "A");
  assert.ok(suiteScan(planFor(["contracts/right-suite-api.v1.json"])), "a contract change plans the scan");
  assert.ok(suiteScan(planFor(["packages/app-update/src/suite-api.generated.ts"])), "a projection change plans the scan");
  assert.ok(suiteScan(planFor(["swift/RightKitSwift/Sources/RightKitLicense/RightSuiteAPI.generated.swift"])), "a change to the Swift projection plans the scan");
  assert.equal(suiteScan(planFor(["packages/release/README.md"])), undefined, "an unrelated change does not");
  const only = (plan, extra = {}) => runScans(plan, { ...deps({ ...realFs }), classes: ["A"], exclude: (s) => s.id !== "suite-api", ...extra });
  const passing = await only(planFor(["contracts/right-suite-api.v1.json"]));
  const row = passing.scans.find((s) => s.id === "suite-api");
  assert.equal(row.status, "pass", row.detail);
  const drifted = await only(planFor(["contracts/right-suite-api.v1.json"]), {
    readFile: (p) => (p.endsWith("suite-api.generated.ts") ? `${read(p)} ` : read(p)),
  });
  const bad = drifted.scans.find((s) => s.id === "suite-api");
  assert.equal(bad.status, "fail");
  assert.match(bad.detail, /suite-api\.generated\.ts/);
  const swiftDrift = await only(planFor(["contracts/right-suite-api.v1.json"]), {
    readFile: (p) => (p.endsWith("RightSuiteAPI.generated.swift") ? `${read(p)} ` : read(p)),
  });
  const badSwift = swiftDrift.scans.find((s) => s.id === "suite-api");
  assert.equal(badSwift.status, "fail");
  assert.match(badSwift.detail, /RightSuiteAPI\.generated\.swift/);
});

// ---- gate false positives found by full-gate dry runs on real app branches (0.6.6) ----------------------------------------------------------
// FP1 the linter an app has is the one it configures; FP2 an npm test script that runs the broker is marked; FP3 several independent pnpm roots.

const appManifest = '{"name":"app","license":"MIT","scripts":{"test":"x"}}';
const lintPlan = (files, units = [{ name: "app", dir: "." }]) => planFor(["src/a.ts"], { "package.json": appManifest, "src/a.ts": "", ...files }, { rustUnits: [], npmUnits: units }).plan;

test("lint: a Biome-only app is planned biome, never eslint (ViewRight and ScrapeRight have biome.json and no ESLint config)", () => {
  for (const config of ["biome.json", "biome.jsonc"]) {
    const p = lintPlan({ [config]: "{}" });
    const biome = scanOf(p, "biome:app");
    assert.ok(biome, `${config}: ${ids(p).join(" ")}`);
    assert.deepEqual([biome.tool, biome.args, biome.cwd, biome.class], ["pnpm", ["exec", "biome", "lint", "."], ".", "A"]);
    assert.equal(biome.command, "pnpm_config_verify_deps_before_run=false pnpm exec biome lint .", "the pnpm dependency check is off for the run (B4)");
    assert.equal(scanClassOf("biome:app"), "A");
    assert.ok(!ids(p).includes("eslint:app"), `${config}: a Biome app has no ESLint config, so eslint . would fail with "couldn't find an eslint.config": ${ids(p).join(" ")}`);
  }
});

test("lint: eslint is planned for any ESLint config (flat or legacy) and never biome; both configs plan both; neither plans neither", () => {
  for (const config of ["eslint.config.js", "eslint.config.mjs", "eslint.config.cjs", "eslint.config.ts", "eslint.config.mts", "eslint.config.cts",
    ".eslintrc", ".eslintrc.json", ".eslintrc.js", ".eslintrc.cjs", ".eslintrc.yaml", ".eslintrc.yml"]) {
    const p = lintPlan({ [config]: "" });
    assert.ok(ids(p).includes("eslint:app"), config);
    assert.ok(!ids(p).includes("biome:app"), `${config} is no Biome config`);
  }
  assert.deepEqual(scanOf(lintPlan({ "eslint.config.mjs": "" }), "eslint:app").args, ["exec", "eslint", "."]);
  const both = lintPlan({ "eslint.config.mjs": "", "biome.json": "{}" });
  assert.ok(ids(both).includes("eslint:app") && ids(both).includes("biome:app"), "both tools configured: both run");
  const neither = lintPlan({});
  assert.ok(!ids(neither).some((i) => /^(eslint|biome):/.test(i)), "no linter config: no lint scan");
  assert.ok(ids(neither).includes("test:npm:app"), "the other npm scans are unaffected");
});

test("lint: a config is found in the unit's directory or any ancestor, and only there", () => {
  const units = [{ name: "web", dir: "apps/web" }, { name: "docs", dir: "apps/docs" }, { name: "tool", dir: "tools/t" }];
  const files = {
    "apps/web/package.json": appManifest, "apps/docs/package.json": appManifest, "tools/t/package.json": appManifest,
    "apps/web/biome.json": "{}", "apps/eslint.config.js": "",
  };
  const p = planFor(["apps/web/package.json", "apps/docs/package.json", "tools/t/package.json"], files, { rustUnits: [], npmUnits: units }).plan;
  assert.deepEqual(ids(p).filter((i) => /^(eslint|biome):/.test(i)).sort(), ["biome:web", "eslint:docs", "eslint:web"], "web: its own Biome and the apps/ ESLint config; docs: the apps/ ESLint config; tools/t: nothing");
  const root = planFor(["apps/web/package.json", "tools/t/package.json"], { ...files, "biome.json": "{}" }, { rustUnits: [], npmUnits: units }).plan;
  assert.deepEqual(ids(root).filter((i) => /^biome:/.test(i)).sort(), ["biome:tool", "biome:web"], "a repository-level config covers every unit");
});

// ---- FP2: the package script chain that runs the broker -------------------------------------------------------------------------------------------

test("scriptBrokerCall: follows pnpm <script>, pnpm run <script>, npm run and yarn through the same package.json to a rustright or cargo call", () => {
  // ViewRight: test:e2e is the broker call; test:edge is plain vitest.
  assert.deepEqual(scriptBrokerCall({ test: "pnpm test:edge && pnpm test:e2e", "test:edge": "vitest run", "test:e2e": "rustright storage run --app viewright -- right-release test" }),
    { tool: "rustright", via: ["test", "test:e2e"], command: "rustright storage run --app viewright -- right-release test" });
  // PostRight: test:rust is two broker commands.
  const post = scriptBrokerCall({ test: "pnpm run test:rust && pnpm run test:e2e", "test:rust": "rustright cargo build -p postright-engine && rustright cargo test --workspace", "test:e2e": "rustright storage run -- x" });
  assert.deepEqual([post.tool, post.via, post.command], ["rustright", ["test", "test:rust"], "rustright cargo build -p postright-engine"]);
  assert.equal(scriptBrokerCall({ test: "cargo test --workspace" }).tool, "cargo", "plain cargo is the unmanaged toolchain on such a host");
  assert.equal(scriptBrokerCall({ test: "npm run unit && npm run e2e", unit: "vitest", e2e: "rustright cargo test" }).via.join(">"), "test>e2e");
  assert.equal(scriptBrokerCall({ test: "yarn e2e", e2e: "rustright x" }).via.join(">"), "test>e2e");
  assert.equal(scriptBrokerCall({ test: "yarn run e2e", e2e: "rustright x" }).via.join(">"), "test>e2e");
  assert.equal(scriptBrokerCall({ test: "pnpm -s run e2e", e2e: "rustright x" }).via.join(">"), "test>e2e", "options before the subcommand");
  assert.equal(scriptBrokerCall({ test: "pnpm run --if-present e2e", e2e: "rustright x" }).via.join(">"), "test>e2e", "options after run");
  assert.equal(scriptBrokerCall({ test: "pnpm --dir . run e2e", e2e: "rustright x" }).via.join(">"), "test>e2e", "--dir . is this package");
  assert.equal(scriptBrokerCall({ test: "pnpm --dir=. e2e", e2e: "rustright x" }).via.join(">"), "test>e2e");
  assert.equal(scriptBrokerCall({ test: "pnpm --reporter silent e2e", e2e: "rustright x" }).via.join(">"), "test>e2e", "an option value is not the subcommand");
});

test("scriptBrokerCall: sees the tool through env words, wrappers, pipes, subshells and the pre/post hooks of each script", () => {
  for (const test_ of ["FOO=1 rustright cargo test", "cross-env CI=1 rustright cargo test", "pnpm exec rustright cargo test", "npx rustright cargo test", "env -i X=1 cargo test",
    "vitest run; rustright cargo test", "vitest run | cargo test", "(cd x && cargo test)", "vitest || rustright x", "time cargo test", "C:\\tools\\rustright.exe cargo test"]) {
    assert.ok(scriptBrokerCall({ test: test_ }), test_);
  }
  assert.deepEqual(scriptBrokerCall({ test: "vitest run", pretest: "rustright cargo build" }).via, ["pretest"], "pretest runs before test");
  assert.deepEqual(scriptBrokerCall({ test: "vitest run", posttest: "cargo clean" }).via, ["posttest"], "posttest runs after it");
  assert.deepEqual(scriptBrokerCall({ test: "pnpm run a", a: "x", posta: "cargo test" }).via, ["test", "posta"], "the hooks of a followed script");
});

test("scriptBrokerCall: no call where the tool is only an argument, quoted, in a file or in another package; scripts that are not strings are ignored", () => {
  for (const scripts of [
    { test: "vitest run" },
    { test: "pnpm test:edge && pnpm build", "test:edge": "vitest run", build: "vite build" },
    { test: "echo rustright cargo" }, { test: 'echo "ok && rustright x"' }, { test: "node scripts/rustright.mjs" }, { test: "sh scripts/test.sh" }, { test: "rustrighter x" },
    { test: "pnpm run missing" }, { test: "pnpm --filter other test", other: "x" }, { test: "pnpm -r run e2e", e2e: "rustright x" }, { test: "pnpm --dir ../x run e2e", e2e: "rustright x" },
    { test: "pnpm --workspace-root run e2e", e2e: "rustright x" }, { test: "npm run -w pkg e2e", e2e: "rustright x" }, { test: "pnpm install --frozen-lockfile" },
    { test: 3 }, { test: ["cargo test"] }, { test: null }, {},
  ]) assert.equal(scriptBrokerCall(scripts), null, JSON.stringify(scripts));
  for (const bad of [null, undefined, "cargo test", ["cargo test"], 3]) assert.equal(scriptBrokerCall(bad), null);
  assert.equal(scriptBrokerCall({ test: "x".repeat(200000) }), null, "a huge script is bounded, not a hang");
  assert.equal(scriptBrokerCall({ build: "cargo build" }, "build").tool, "cargo", "any entry script");
});

test("scriptBrokerCall: bounded in depth and safe against cycles", () => {
  assert.equal(scriptBrokerCall({ test: "pnpm run a", a: "pnpm run test" }), null, "a cycle ends");
  assert.equal(scriptBrokerCall({ test: "pnpm run test" }), null, "a script that runs itself ends");
  assert.equal(scriptBrokerCall({ test: "pnpm run a && pnpm run b", a: "pnpm run c", b: "pnpm run c", c: "vitest" }), null, "a diamond is visited once");
  const chain = (length, last) => Object.fromEntries(Array.from({ length }, (_, i) => [i === 0 ? "test" : `s${i}`, i === length - 1 ? last : `pnpm run s${i + 1}`]));
  assert.ok(scriptBrokerCall(chain(8, "cargo test")), "eight scripts deep is followed");
  assert.equal(scriptBrokerCall(chain(12, "cargo test")), null, "twelve deep is past the default bound of 8");
  assert.ok(scriptBrokerCall(chain(12, "cargo test"), "test", { maxDepth: 20 }), "the bound is a parameter");
});

test("test:npm scans carry brokerCall when the test script chain runs the broker; all project tests are class B", () => {
  const viewright = { name: "viewright", license: "MIT", scripts: { test: "pnpm test:edge && pnpm test:e2e", "test:edge": "vitest run", "test:e2e": "rustright storage run --app viewright -- right-release test" } };
  const plain = { name: "viewright", license: "MIT", scripts: { test: "vitest run" } };
  const planOf = (manifestJson) => planFor(["package.json"], { "package.json": JSON.stringify(manifestJson) }, { rustUnits: [], npmUnits: [{ name: "viewright", dir: "." }] }).plan;
  const marked = scanOf(planOf(viewright), "test:npm:viewright");
  assert.deepEqual(marked.brokerCall, { tool: "rustright", via: ["test", "test:e2e"], command: "rustright storage run --app viewright -- right-release test" });
  assert.equal(scanOf(planOf(plain), "test:npm:viewright").brokerCall, undefined);
  // An opaque test can execute a compiler even when its script text does not name one.
  assert.equal(marked.class, "B");
  assert.match(marked.classReason, /reaches the broker/);
  assert.equal(scanOf(planOf(plain), "test:npm:viewright").class, "B");
  assert.deepEqual(marked.args, ["--dir", ".", "run", "test"]);
  assert.equal(marked.tool, "pnpm", "the scan itself still runs pnpm; only the gate's deferral reads the marker");
});

// ---- FP3: several independent pnpm roots -----------------------------------------------------------------------------------------------------------

const rootsFiles = {
  "apps/a/package.json": '{"name":"a","license":"MIT","scripts":{"test":"x"}}', "apps/a/pnpm-lock.yaml": "", "apps/a/tsconfig.json": "{}", "apps/a/src/x.ts": "",
  "apps/b/package.json": '{"name":"b","license":"MIT","scripts":{"test":"x"}}', "apps/b/pnpm-lock.yaml": "", "apps/b/biome.json": "{}", "apps/b/src/y.ts": "",
};
const rootsUnits = [{ name: "apps-a", dir: "apps/a", root: "apps/a" }, { name: "apps-b", dir: "apps/b", root: "apps/b" }];
const rootsPlan = (changed, files = rootsFiles, over = {}) => planFor(changed, files, { rustUnits: [], npmUnits: rootsUnits, npmRoots: ["apps/a", "apps/b"], ...over }).plan;

test("pnpm roots: each root gets its own lockfile and audit scans in its directory, and each unit its own tsc, lint and test (CodeRight: two apps, no root package.json)", () => {
  const p = rootsPlan(["apps/a/src/x.ts", "apps/b/pnpm-lock.yaml"]);
  const want = ["pnpm-lockfile:apps/a", "pnpm-audit:apps/a", "pnpm-lockfile:apps/b", "pnpm-audit:apps/b", "tsc:apps-a", "test:npm:apps-a", "biome:apps-b", "test:npm:apps-b"];
  for (const id of want) assert.ok(ids(p).includes(id), `${id} in ${ids(p).join(" ")}`);
  assert.ok(!ids(p).includes("pnpm-lockfile") && !ids(p).includes("pnpm-audit"), "nothing is planned at the repository root, which holds no package.json (it failed with: No package.json found)");
  for (const id of ["pnpm-lockfile", "pnpm-audit"]) {
    for (const root of ["apps/a", "apps/b"]) {
      const s = scanOf(p, `${id}:${root}`);
      assert.deepEqual([s.cwd, s.root, s.class, s.tool], [root, "content", "A", "pnpm"], s.id);
      assert.equal(scanClassOf(s.id), "A");
    }
  }
  assert.deepEqual(scanOf(p, "pnpm-lockfile:apps/a").args, scanOf(planFor(["packages/p/package.json"], { "packages/p/package.json": appManifest }).plan, "pnpm-lockfile").args, "the same command as the repository-root scan");
  assert.deepEqual(scanOf(p, "pnpm-lockfile:apps/a").env, scanOf(p, "pnpm-audit:apps/b").env, "no pnpmfile hooks and no lifecycle scripts, as at the root");
  assert.equal(scanOf(p, "tsc:apps-a").cwd, "apps/a");
  assert.deepEqual(scanOf(p, "test:npm:apps-b").args, ["--dir", "apps/b", "run", "test"]);
  assert.ok(!ids(p).includes("eslint:apps-b") && !ids(p).includes("biome:apps-a"), "each unit is linted by the tool it configures");
});

test("pnpm roots: a change in one root plans that root only; a root's own install graph puts all of its units in scope", () => {
  const onlyA = rootsPlan(["apps/a/src/x.ts"]);
  assert.ok(ids(onlyA).includes("pnpm-lockfile:apps/a") && !ids(onlyA).some((i) => i.includes("apps/b") || i.endsWith("apps-b")), ids(onlyA).join(" "));
  const members = { ...rootsFiles, "apps/a/packages/ui/package.json": '{"name":"ui","license":"MIT","scripts":{"test":"x"}}', "apps/a/pnpm-workspace.yaml": "packages:\n  - 'packages/*'\n" };
  const units = [...rootsUnits, { name: "apps-a-packages-ui", dir: "apps/a/packages/ui", root: "apps/a" }];
  const wide = rootsPlan(["apps/a/pnpm-lock.yaml"], members, { npmUnits: units });
  assert.ok(ids(wide).includes("test:npm:apps-a") && ids(wide).includes("test:npm:apps-a-packages-ui"), `a root lock change reaches the member: ${ids(wide).join(" ")}`);
  assert.ok(!ids(wide).includes("test:npm:apps-b"), "another root is untouched");
  const npmrc = rootsPlan(["apps/b/.npmrc"], { ...rootsFiles, "apps/b/.npmrc": "x=1" });
  assert.ok(ids(npmrc).includes("test:npm:apps-b") && !ids(npmrc).includes("test:npm:apps-a"), "a root's .npmrc");
  const stray = rootsPlan(["package.json"], { ...rootsFiles, "package.json": "{}" });
  assert.ok(!ids(stray).some((i) => i.startsWith("pnpm-") || i.startsWith("test:npm:")), "a repository-root file belongs to no pnpm root here");
});

test("pnpm roots: the repository root keeps its unsuffixed ids beside a nested root, and a nested file does not plan the root's scans", () => {
  const files = { ...rootsFiles, "package.json": appManifest, "pnpm-lock.yaml": "", "src/r.ts": "" };
  const units = [{ name: "app", dir: "." }, rootsUnits[0]];
  const opts = { npmUnits: units, npmRoots: [".", "apps/a"] };
  const nested = rootsPlan(["apps/a/src/x.ts"], files, opts);
  assert.ok(ids(nested).includes("pnpm-lockfile:apps/a") && !ids(nested).includes("pnpm-lockfile"), "apps/a/** belongs to the nested root only");
  const root = rootsPlan(["src/r.ts"], files, opts);
  assert.ok(ids(root).includes("pnpm-lockfile") && ids(root).includes("pnpm-audit") && ids(root).includes("tsc:app") === false, ids(root).join(" "));
  assert.ok(!ids(root).some((i) => i.endsWith("apps/a") || i === "test:npm:apps-a"), "and the nested root is untouched");
  assert.equal(scanOf(root, "pnpm-lockfile").cwd, undefined, "the repository root's scans run at the root, as before");
  const both = rootsPlan(["src/r.ts", "apps/a/src/x.ts"], files, opts);
  assert.ok(ids(both).includes("pnpm-lockfile") && ids(both).includes("pnpm-lockfile:apps/a"));
});

test("pnpm roots: a repository with one root plans exactly what it did - same ids, commands and digest - whether or not the roots are listed", () => {
  const files = { "packages/p/package.json": appManifest, "packages/p/tsconfig.json": "{}", "packages/p/eslint.config.mjs": "", "package.json": appManifest };
  const units = [{ name: "app", dir: "." }, { name: "p", dir: "packages/p" }];
  const changed = ["packages/p/package.json", "package.json"];
  const legacy = planFor(changed, files, { rustUnits: [], npmUnits: units }).plan;
  const listed = planFor(changed, files, { rustUnits: [], npmUnits: units, npmRoots: ["."] }).plan;
  const dflt = planFor(changed, files, {}).plan;
  const view = (plan) => plan.scans.map((s) => [s.id, s.command, s.class, s.cwd ?? null]);
  assert.deepEqual(view(listed), view(legacy));
  assert.equal(listed.scanSetDigest, legacy.scanSetDigest);
  assert.deepEqual(ids(legacy).filter((i) => i.startsWith("pnpm-")), ["pnpm-lockfile", "pnpm-audit"]);
  assert.ok(ids(dflt).includes("pnpm-lockfile") && ids(dflt).includes("pnpm-audit"), "no npmRoots at all (CI, local-qualify): the root pair, as before");
  const none = planFor(["docs/package.json"], { "docs/package.json": "{}" }, { rustUnits: [], npmUnits: [] });
  assert.ok(ids(none.plan).includes("pnpm-lockfile"), "without a roots list, a nested package.json still plans the root pair (CI publication scans rely on it)");
  const empty = planFor(["docs/package.json"], { "docs/package.json": "{}" }, { rustUnits: [], npmUnits: [], npmRoots: [] }).plan;
  assert.ok(!ids(empty).some((i) => i.startsWith("pnpm-")), "an empty roots list: this repository has no pnpm root, so no pnpm scan");
});

test("pnpm roots: a root that is not a plain repository-relative directory, or a unit outside its root, is refused and never run", () => {
  const bad = rootsPlan(["apps/a/src/x.ts"], rootsFiles, { npmRoots: ["apps/a", "../x", "/abs"] });
  assert.equal(ids(bad).filter((i) => i.startsWith("path-policy:")).length, 2);
  assert.ok(!bad.scans.some((s) => s.args.some((a) => a.includes(".."))));
  const outside = rootsPlan(["apps/a/src/x.ts"], rootsFiles, { npmUnits: [{ name: "apps-a", dir: "apps/a", root: "apps/b" }], npmRoots: [] });
  assert.ok(ids(outside).some((i) => i.startsWith("path-policy:")), "a unit whose root does not hold it");
  assert.throws(() => rootsPlan(["apps/a/src/x.ts"], rootsFiles, { npmRoots: "apps/a" }), /npmRoots must be/);
  assert.throws(() => rootsPlan(["apps/a/src/x.ts"], rootsFiles, { npmUnits: [{ name: "a", dir: "apps/a", root: 3 }] }), /string root/);
});

test("advisory scans: cargo-deny and cargo-audit run offline against the pinned database, and a pin change is a different scan", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const log = []; const ensured = [];
  const result = await runScans(plan, deps({ ...fs, classes: ["A"], spawn: fakeSpawn({ log }), ensureAdvisoryDb: (o) => { ensured.push(o); return "/cache/advisory-db/pinned"; } }));
  assert.equal(result.ok, true);
  assert.equal(ensured.length, 1, "materialised once for both scans");
  assert.equal(ensured[0].pin.commit, "21d909e4c8bd4e14c7aea58bf980c881a0053ab1");
  const deny = log.find((c) => c.includes("deny") && c.includes("check")).slice(2);
  assert.deepEqual([...deny.slice(0, 2), ...deny.slice(4)], ["deny", "--frozen", "--config", "/tmp/rk-deny/deny.toml", "check"]);
  assert.equal(deny[2], "--metadata-path");
  assert.match(deny[3], /rk-deny-metadata-[^/\\]+[/\\]metadata\.json$/, "metadata resolved online & --locked first, so --frozen never needs a warm cargo cache");
  assert.ok(log.some((c) => c.includes("metadata") && c.includes("--locked") && !c.includes("--no-deps")), "the full --locked metadata is resolved before cargo-deny");
  assert.deepEqual(log.find((c) => c.includes("audit") && c.includes("--db")).slice(2), ["audit", "--db", "/cache/advisory-db/pinned", "--no-fetch"]);
  const other = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], {}, { advisoryPin: { url: "https://github.com/rustsec/advisory-db", commit: "b".repeat(40) } }).plan;
  assert.notEqual(other.scans.find((s) => s.id === "cargo-deny").command, plan.scans.find((s) => s.id === "cargo-deny").command);
});

test("cargo-deny: crate sources are fetched online & --locked before metadata and deny; a failed, refused or timed-out fetch fails the row before either runs", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const log = [];
  const ok = await runScans(plan, deps({ ...fs, classes: ["A"], spawn: fakeSpawn({ log }) }));
  assert.equal(ok.scans.find((s) => s.id === "cargo-deny").status, "pass");
  const at = (pred) => log.findIndex(pred);
  const fetchAt = at((c) => c.includes("fetch") && c.includes("--locked")), metadataAt = at((c) => c.includes("metadata") && c.includes("--locked") && !c.includes("--no-deps")), denyAt = at((c) => c.includes("deny") && c.includes("check"));
  assert.ok(fetchAt >= 0 && fetchAt < metadataAt && metadataAt < denyAt, `fetch ${fetchAt} < metadata ${metadataAt} < deny ${denyAt}`);
  assert.ok(!log[fetchAt].includes("--offline") && !log[fetchAt].includes("--frozen"), "the prefetch is online");
  const outcomes = {
    FETCH: () => ({ status: 101, stdout: "", stderr: "error: failed to download `rightkit-qa v0.9.1`\n" }),
    SPAWN_ERROR: () => ({ error: new Error("rustright managed-agent: request refused"), status: null }),
    TIMEOUT: () => ({ error: Object.assign(new Error("timed out"), { code: "ETIMEDOUT" }), status: null }),
  };
  for (const [want, result] of Object.entries(outcomes)) {
    const seen = []; const inner = fakeSpawn({ log: seen });
    const spawn = (command, args, o) => (args.includes("fetch") ? (seen.push([command, ...args]), result()) : inner(command, args, o));
    const r = await runScans(plan, deps({ ...fs, classes: ["A"], spawn }));
    const row = r.scans.find((s) => s.id === "cargo-deny");
    assert.equal(row.status, "fail", want);
    assert.equal(row.code, want === "SPAWN_ERROR" ? "FETCH" : want, `${want}: ${row.detail}`);
    assert.ok(!seen.some((c) => c.includes("deny") && c.includes("check")) && !seen.some((c) => c.includes("metadata") && c.includes("--locked") && !c.includes("--no-deps")), `${want}: neither metadata nor deny runs after a failed fetch`);
    assert.equal(r.ok, false, `${want}: class A is red`);
  }
});

test("rightkit#1257: cargo-deny's auxiliary metadata that cannot run or exits non-zero is AUX_METADATA, never a deterministic red", async () => {
  const { deterministicMarker } = await import("./snapshot-check.mjs");
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const outcomes = {
    "execution error": () => ({ error: new Error("rustright managed-agent: transport reset"), status: null }),
    "non-zero exit": () => ({ status: 101, stdout: "", stderr: "error: failed to load manifest\n" }),
  };
  for (const [name, result] of Object.entries(outcomes)) {
    const inner = fakeSpawn({ log: [] });
    const spawn = (command, args, o) => (args.includes("metadata") && args.includes("--locked") && !args.includes("--no-deps") ? result() : inner(command, args, o));
    const r = await runScans(plan, deps({ ...fs, classes: ["A"], spawn }));
    const row = r.scans.find((s) => s.id === "cargo-deny");
    assert.equal(row.status, "fail", name);
    assert.equal(row.code, "AUX_METADATA", `${name}: ${row.detail}`);
    assert.match(row.detail, /cargo metadata for cargo-deny failed/);
    assert.equal(deterministicMarker({ scans: [row] }, "e".repeat(64)), null, `${name}: no reusable red`);
  }
});

test("advisory scans: an unavailable pinned database fails both scans and no tool runs", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const log = [];
  const result = await runScans(plan, deps({ ...fs, classes: ["A"], spawn: fakeSpawn({ log }), ensureAdvisoryDb: () => { throw new Error("advisory database x is not available"); } }));
  for (const id of ["cargo-deny", "cargo-audit"]) {
    const row = result.scans.find((s) => s.id === id);
    assert.equal(row.status, "fail"); assert.equal(row.code, "ADVISORY_DB"); assert.match(row.detail, /not available/);
  }
  assert.ok(!log.some((c) => c.includes("--offline") || c.includes("--no-fetch")));
  assert.equal(result.ok, false);
});

test("class A latch: an ADVISORY_DB failure in cargo-deny (the early return before the scan spawns) still stops class B, whose rows report not-run", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  assert.ok(ids(plan, "B").length > 0, "the plan has class B scans to hold back");
  const result = await runScans(plan, deps({ ...fs, ensureAdvisoryDb: () => { throw new Error("no advisory db"); } }), { classes: ["A", "B"] });
  const deny = result.scans.find((s) => s.id === "cargo-deny");
  assert.equal(deny.status, "fail");
  assert.equal(deny.code, "ADVISORY_DB");
  assert.match(deny.detail, /no advisory db/);
  assert.equal(result.ok, false);
  assert.ok(bRows(result).length > 0, "class B rows are in the result");
  for (const row of bRows(result)) {
    assert.equal(row.status, "not-run", row.id);
    assert.match(row.detail, /class A scan failed/, row.id);
  }
});

test("advisory scans: a workspace without deny.toml gets RightKit's policy, never cargo-deny's empty default", () => {
  const text = readFileSync(new URL("./deny-default.toml", import.meta.url), "utf8");
  assert.match(text, /\[licenses\][\s\S]*allow = \[[\s\S]*"MIT"[\s\S]*"Apache-2\.0"/);
  assert.match(text, /\[licenses\.private\]\nignore = true/);
  assert.match(text, /unknown-registry = "deny"/);
  const src = readFileSync(new URL("./deterministic-scans.mjs", import.meta.url), "utf8");
  assert.match(src, /deny-default\.toml/);
});

test("actionlint needs shellcheck: without it the workflow scan fails instead of passing its run: scripts unchecked", async () => {
  const { fs, plan } = planFor([".github/workflows/ci.yml"], { ".github/workflows/ci.yml": "on: push\njobs: {}\n" }, { all: true, tier: "release" });
  const scan = plan.scans.find((s) => s.id === "actionlint");
  assert.deepEqual(scan.requires, ["shellcheck"]);
  const missing = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ missing: ["shellcheck"] }) }));
  const row = missing.scans.find((s) => s.id === "actionlint");
  assert.equal(row.status, "fail");
  assert.equal(row.code, "TOOL_MISSING");
  assert.match(row.detail, /shellcheck/);
  const present = await runScans(plan, deps({ ...fs }));
  assert.equal(present.scans.find((s) => s.id === "actionlint").status, "pass");
});

test("json-parse reads tsconfig, jsconfig and .vscode settings as JSON with comments; everything else stays strict", async () => {
  const files = { "tsconfig.json": "{\n  // strict\n  \"compilerOptions\": { /* x */ \"strict\": true, },\n}\n", "app/tsconfig.app.json": "{ \"a\": 1, // c\n}", "package.json": "{ \"a\": 1 // c\n}" };
  const { fs, plan } = planFor(Object.keys(files), files);
  const result = await runScans(plan, deps({ ...fs }));
  const row = result.scans.find((s) => s.id === "json-parse");
  assert.equal(row.status, "fail");
  assert.match(row.detail, /package\.json/);
  assert.doesNotMatch(row.detail, /tsconfig/);
});

test("advisory exceptions: an app workspace whose deny.toml ignores an advisory needs its own ledger, checked like RightKit's", async () => {
  const deny = "[advisories]\nignore = [\n  { id = \"RUSTSEC-2024-0429\", reason = \"Linux only\" },\n]\n";
  // An app: no ci/advisory-exceptions.json (that file is RightKit's own ledger for its root workspace).
  const appFiles = Object.fromEntries(Object.entries({ ...crateFiles, "deny.toml": deny }).filter(([k]) => k !== "ci/advisory-exceptions.json"));
  const fs = fakeFs(appFiles, appFiles);
  const plan = planScans({ changed: ["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32" });
  const scan = plan.scans.find((s) => s.id.startsWith("advisory-exceptions") && s.exceptionsFile);
  assert.ok(scan, plan.scans.map((s) => s.id).join(" "));
  assert.equal(scan.exceptionsFile, ".rightkit/advisory-exceptions.json");
  const result = await runScans(plan, deps({ ...fs }));
  const row = result.scans.find((s) => s.id === scan.id);
  assert.equal(row.status, "fail");
  assert.match(row.detail, /\.rightkit\/advisory-exceptions\.json/);
});

test("advisory-exceptions: `ignore = []` followed by a later table is an empty list, so no ledger is required; a listed id still requires it (Pulse, 2026-10-27)", () => {
  const crate = { "crates/foo/Cargo.toml": '[package]\nname = "foo"\nversion = "1.0.0"\nlicense = "MIT"\n', "crates/foo/src/lib.rs": "", "Cargo.toml": '[workspace]\nmembers = ["crates/foo"]\n' };
  const planned = (deny) => {
    const files = { ...crate, "deny.toml": deny };
    const fs = fakeFs(files, files);
    const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", includeTests: false });
    return plan.scans.some((s) => s.id.startsWith("advisory-exceptions"));
  };
  assert.equal(planned('[advisories]\nignore = []\n\n[licenses]\nallow = ["MIT"]\n'), false, "an empty list followed by [licenses] is empty");
  assert.equal(planned('[advisories]\nignore = [\n]\n[licenses]\nallow = ["MIT"]\n'), false, "an empty multi-line list is empty");
  assert.equal(planned('[advisories]\nignore = ["RUSTSEC-2024-0001"]\n[licenses]\nallow = ["MIT"]\n'), true, "a listed advisory needs the ledger");
  assert.equal(planned('[advisories]\nignore = [\n  "RUSTSEC-2024-0001",\n]\n'), true, "a multi-line list with an entry needs the ledger");
});

test("secret-scan: in a live tree (the content root is a git toplevel) git-ignored paths are skipped; in an export nothing is", async () => {
  const files = { "packages/app/package.json": '{"name":"app","private":true}', "package.json": '{"name":"root","private":true}' };
  const fs = fakeFs(files, files);
  const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: CONTENT, ...fs, platform: "linux", includeTests: false });
  const seen = [];
  const scanSecrets = async () => (dir, opts) => { seen.push(opts.skip ?? null); return []; };
  const gitLive = (base) => (command, args, options) => {
    if (command !== "git") return base(command, args, options);
    if (args[0] === "rev-parse") return { status: 0, stdout: `${CONTENT}\n`, stderr: "" };
    if (args[0] === "ls-files") return { status: 0, stdout: ".right-release/\0dist/out.js\0", stderr: "" };
    return { status: 1, stdout: "", stderr: "" };
  };
  await runScans(plan, { ...deps({ ...fs, spawn: gitLive(fakeSpawn()) }), classes: ["A"], scanSecrets });
  const skip = seen.find(Boolean);
  assert.ok(skip, "a live tree hands the scanner a skip predicate");
  assert.equal(skip(path.join(CONTENT, ".right-release", "ios", "DerivedData", "x.mjs")), true, "a file under an ignored directory");
  assert.equal(skip(path.join(CONTENT, ".right-release")), true, "the ignored directory itself");
  assert.equal(skip(path.join(CONTENT, "dist", "out.js")), true, "an ignored file");
  assert.equal(skip(path.join(CONTENT, "src", "a.mjs")), false, "a tracked path");
  assert.equal(skip(path.join(CONTENT, "dist", "other.js")), false, "an unlisted file in a partly ignored directory");
  // An export is not a git toplevel: git answers another directory (or fails), so nothing is skipped.
  seen.length = 0;
  const gitExport = (base) => (command, args, options) => command === "git" ? { status: 0, stdout: "/somewhere/else\n", stderr: "" } : base(command, args, options);
  await runScans(plan, { ...deps({ ...fs, spawn: gitExport(fakeSpawn()) }), classes: ["A"], scanSecrets });
  assert.ok(seen.length > 0 && seen.every((s) => s === null), "an export scans every file");
});

test("rustfmt scans are batched per edition (RUSTFMT_BATCH files each) so a large tree never overflows Windows' command line; the first batch keeps the plain id", () => {
  const { RUSTFMT_BATCH } = scansModule;
  const n = RUSTFMT_BATCH * 2 + 5;
  const files = { "Cargo.toml": '[workspace]\nmembers = ["crates/big"]\n', "crates/big/Cargo.toml": '[package]\nname = "big"\nversion = "1.0.0"\nedition = "2021"\nlicense = "MIT"\n' };
  for (let i = 0; i < n; i += 1) files[`crates/big/src/m${String(i).padStart(4, "0")}.rs`] = "";
  const fs = fakeFs(files, files);
  const plan = planScans({ changed: Object.keys(files), contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "win32", includeTests: false });
  const fmt = plan.scans.filter((s) => s.id.startsWith("rustfmt:2021"));
  assert.deepEqual(fmt.map((s) => s.id), ["rustfmt:2021", "rustfmt:2021:2", "rustfmt:2021:3"]);
  assert.deepEqual(fmt.map((s) => s.args.length - 3), [RUSTFMT_BATCH, RUSTFMT_BATCH, 5]);
  const all = fmt.flatMap((s) => s.args.slice(3));
  assert.equal(new Set(all).size, n, "every file exactly once");
  assert.deepEqual(all, [...all].sort(), "sorted across batches");
});

test("suite-api is planned only by the repository's in-tree gate; an installed copy notes it and plans nothing (the broker's pinned gate, 2026-10-27)", () => {
  const { inTreeGate } = scansModule;
  const files = { "contracts/right-suite-api.v1.json": "{}", "packages/release/suite-api.generated.mjs": "", "scripts/gen-suite-api.mjs": "" };
  const fs = fakeFs(files, files);
  // CONTENT is a fake root: this test file's own package is not its in-tree gate.
  assert.equal(inTreeGate(CONTENT, fs.exists), false);
  const plan = planScans({ changed: ["packages/release/suite-api.generated.mjs"], contentRoot: CONTENT, liveRoot: LIVE, ...fs, platform: "linux", includeTests: false });
  assert.equal(plan.scans.some((s) => s.id === "suite-api"), false);
  assert.ok(plan.notes.some((n) => /suite-api: RightKit's own generator contract runs from the in-tree gate/.test(n)), plan.notes.join("\n"));
  // The real repository root is this gate's in-tree home: a commit check (contentRoot = the exported snapshot, liveRoot = the
  // checkout) still plans the scan, as the in-tree gate on HEAD and CI do (reviewer, 2026-10-27: the snapshot path alone skipped it).
  const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
  assert.equal(inTreeGate(repoRoot), true);
  const realFs = fsModule;
  const commitPlan = planScans({ changed: ["packages/release/suite-api.generated.mjs"], contentRoot: CONTENT, liveRoot: repoRoot, ...fs, exists: (p) => fs.exists(p) || realFs.existsSync(p), platform: "linux", includeTests: false });
  assert.equal(commitPlan.scans.some((s) => s.id === "suite-api"), true, "the in-tree gate checking an exported commit plans suite-api");
  assert.ok(!commitPlan.notes.some((n) => /suite-api:/.test(n)));
  // rightkit-gate's commit check hands the snapshot as both contentRoot and liveRoot (class A runs in the export) and names the
  // checkout as trustedRoot: that alone decides.
  const gatePlan = planScans({ changed: ["packages/release/suite-api.generated.mjs"], contentRoot: CONTENT, liveRoot: CONTENT, trustedRoot: repoRoot, ...fs, exists: (p) => fs.exists(p) || realFs.existsSync(p), platform: "linux", includeTests: false });
  assert.equal(gatePlan.scans.some((s) => s.id === "suite-api"), true, "trustedRoot = the checkout plans suite-api although the snapshot is foreign");
  const foreignPlan = planScans({ changed: ["packages/release/suite-api.generated.mjs"], contentRoot: CONTENT, liveRoot: CONTENT, trustedRoot: LIVE, ...fs, platform: "linux", includeTests: false });
  assert.equal(foreignPlan.scans.some((s) => s.id === "suite-api"), false, "a trusted root that is not this gate's repository notes it");
});

// ---- B4: pnpm 11's dependency check before `pnpm run` and `pnpm exec` must not abort a gate scan -----------------------------------------------------------
// CodeRight, 2026-10-25: tsc:, biome: and test:npm: failed in two seconds with a stack through runDepsStatusCheck. pnpm 11 verifies, before every
// `pnpm run` and `pnpm exec`, that node_modules matches pnpm-lock.yaml and answers a stale tree by running `pnpm install`, which wants to purge the
// modules directory and aborts with no TTY. The scan never reached tsc, biome or the tests, and the reported error was the tail of a stack.

// What pnpm 11.25.0 printed for `pnpm exec tsc --version` in that tree (stderr, the paths of the host kept).
const PNPM_ABORT = [
  "[ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY] Aborted removal of modules directory due to no TTY",
  "",
  'If you are running pnpm in CI, set the CI environment variable to "true", or set "confirmModulesPurge" to "false".',
  "[ERROR] Command failed with exit code 1: pnpm install",
  "",
  "pnpm: Command failed with exit code 1: pnpm install",
  "    at getFinalError (file:///root/.local/share/pnpm/.tools/pnpm/11.25.0_tmp_28750/node_modules/pnpm/dist/pnpm.mjs:89986:14)",
  "    at makeError (file:///root/.local/share/pnpm/.tools/pnpm/11.25.0_tmp_28750/node_modules/pnpm/dist/pnpm.mjs:92293:21)",
  "    at boundExeca (file:///root/.local/share/pnpm/.tools/pnpm/11.25.0_tmp_28750/node_modules/pnpm/dist/pnpm.mjs:96532:49)",
  "    at sync2 (file:///root/.local/share/pnpm/.tools/pnpm/11.25.0_tmp_28750/node_modules/pnpm/dist/pnpm.mjs:96687:14)",
  "    at runPnpmCli (file:///root/.local/share/pnpm/.tools/pnpm/11.25.0_tmp_28750/node_modules/pnpm/dist/pnpm.mjs:276906:5)",
  "    at runDepsStatusCheck (file:///root/.local/share/pnpm/.tools/pnpm/11.25.0_tmp_28750/node_modules/pnpm/dist/pnpm.mjs:278122:7)",
  "",
].join("\n");

// A stand-in for pnpm 11 on a stale tree: `pnpm run` and `pnpm exec` abort unless pnpm_config_verify_deps_before_run is `false` in the child's
// environment (the pnpm_config_ spelling; npm_config_ does not turn it off); with it off the tool runs and answers `toolResult`.
function stalePnpm({ log = [], toolResult = { status: 0, stdout: "", stderr: "" } } = {}) {
  const base = fakeSpawn();
  return (command, args, options = {}) => {
    if (path.basename(command).replace(/\.exe$/, "") !== "pnpm" || args[0] === "--version" || args[0] === "install" || args[0] === "audit") return base(command, args);
    const flag = options.env?.pnpm_config_verify_deps_before_run;
    log.push({ args, flag });
    // A passing test run prints its runner's summary (class A test scans record it).
    const testRun = args[0] === "--dir" && args.includes("test");
    if (flag !== "false") return { status: 1, stdout: "", stderr: PNPM_ABORT };
    return testRun && toolResult.status === 0 ? { ...toolResult, stdout: `${toolResult.stdout}${TEST_SUMMARY}` } : toolResult;
  };
}
const jsApp = { "package.json": '{"name":"app","license":"MIT","scripts":{"test":"node --test"}}', "tsconfig.json": "{}", "eslint.config.js": "", "biome.json": "{}", "src/a.ts": "" };
const pnpmUnit = { rustUnits: [], npmUnits: [{ name: "app", dir: "." }] };

test("npm tests are isolated only on an export: on the live checkout (full class A, admission) the cross-app contract tests run for real", () => {
  const exportPlan = planFor(["src/a.ts"], jsApp, pnpmUnit).plan;
  assert.equal(scanOf(exportPlan, "test:npm:app").env.RIGHTKIT_ISOLATED_CHECKOUT, "1");
  const fs = fakeFs({ ...crateFiles, ...jsApp }, { ...crateFiles, ...jsApp });
  const live = planScans({ changed: ["src/a.ts"], contentRoot: LIVE, liveRoot: LIVE, ...fs, platform: "win32", ...pnpmUnit });
  assert.equal(scanOf(live, "test:npm:app").env.RIGHTKIT_ISOLATED_CHECKOUT, undefined);
});

test("B4: the class B pnpm scans (tsc, eslint, biome, test:npm) turn pnpm's dependency check off; the class A lockfile and audit scans and every other scan are unchanged", () => {
  const { plan } = planFor(["src/a.ts"], jsApp, pnpmUnit);
  const ENV = { pnpm_config_verify_deps_before_run: "false" };
  for (const id of ["tsc:app", "eslint:app", "biome:app"]) assert.deepEqual(scanOf(plan, id).env, ENV, id);
  assert.deepEqual(scanOf(plan, "test:npm:app").env, { ...ENV, RIGHTKIT_ISOLATED_CHECKOUT: "1" }, "the isolated checkout flag stays");
  assert.equal(scanOf(plan, "tsc:app").command, "pnpm_config_verify_deps_before_run=false pnpm exec tsc --noEmit -p tsconfig.json");
  assert.equal(scanOf(plan, "test:npm:app").command, "RIGHTKIT_ISOLATED_CHECKOUT=1 pnpm_config_verify_deps_before_run=false pnpm --dir . run test");
  for (const id of ["pnpm-lockfile", "pnpm-audit"]) {
    const scan = scanOf(plan, id);
    assert.ok(scan, id);
    assert.equal(scan.env.pnpm_config_verify_deps_before_run, undefined, `${id} installs into no tree and runs no script: no dependency check to turn off`);
  }
  assert.ok(plan.scans.filter((s) => s.tool !== "pnpm").every((s) => s.env?.pnpm_config_verify_deps_before_run === undefined), "no other scan gets it");
});

test("B4: every class B pnpm scan reaches pnpm with the check off, so a stale node_modules runs the tool or the test instead of aborting", async () => {
  const { fs, plan } = planFor(["src/a.ts"], jsApp, pnpmUnit);
  const log = [];
  const result = await runScans(plan, deps({ ...fs, spawn: stalePnpm({ log }) }));
  assert.equal(result.ok, true, JSON.stringify(scanFailures(result)));
  assert.deepEqual(log.map((c) => c.args[0] === "--dir" ? "test" : c.args[1]).sort(), ["biome", "eslint", "test", "tsc"], "tsc, eslint, biome and the tests all ran");
  assert.ok(log.every((c) => c.flag === "false"), "with the check off in each child's environment");
  // The stand-in does abort when the setting is absent: that is what the unfixed plan hit.
  const stripped = { ...plan, scans: plan.scans.map((s) => (s.tool === "pnpm" && Object.hasOwn(s.env ?? {}, "pnpm_config_verify_deps_before_run") ? { ...s, env: Object.fromEntries(Object.entries(s.env ?? {}).filter(([k]) => k !== "pnpm_config_verify_deps_before_run")) } : s)) };
  const aborted = await runScans(stripped, deps({ ...fs, spawn: stalePnpm() }));
  assert.equal(aborted.ok, false);
  assert.match(aborted.scans.find((r) => r.id === "tsc:app").detail, /ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY/);
});

test("B4: turning the check off masks no real failure: a tool or test that fails still fails the scan with its own output", async () => {
  const { fs, plan } = planFor(["src/a.ts"], jsApp, pnpmUnit);
  const toolResult = { status: 2, stdout: "src/a.ts(1,7): error TS2322: Type 'string' is not assignable to type 'number'.\n", stderr: "" };
  const result = await runScans(plan, deps({ ...fs, spawn: stalePnpm({ toolResult }) }));
  assert.equal(result.ok, false);
  for (const id of ["tsc:app", "eslint:app", "biome:app"]) {
    const row = result.scans.find((r) => r.id === id);
    assert.equal(row.status, "fail", id);
    assert.match(row.detail, /error TS2322/, `${id} reports the tool's own failure`);
  }
  // Tests run only after class A passes: with tsc red they do not start.
  assert.equal(result.scans.find((r) => r.id === "test:npm:app").status, "not-run");
  // A failing test with every content check green still fails with its own output.
  const onlyTest = await runScans(plan, deps({ ...fs, spawn: (command, args, options = {}) => (args[0] === "--dir" && args.includes("test") ? toolResult : stalePnpm()(command, args, options)) }));
  const testRow = onlyTest.scans.find((r) => r.id === "test:npm:app");
  assert.equal(testRow.status, "fail");
  assert.match(testRow.detail, /error TS2322/);
});

test("B4: a failed scan's detail leads with pnpm's bracketed [ERR_PNPM_...] line, not the tail of a stack", () => {
  const detail = scansModule.failureDetail({ status: 1, stdout: "", stderr: PNPM_ABORT });
  assert.match(detail, /^\[ERR_PNPM_ABORTED_REMOVE_MODULES_DIR_NO_TTY\] Aborted removal of modules directory due to no TTY \|/, detail);
  assert.match(detail, /runDepsStatusCheck/, "the stack tail is still there after it");
  // The other shapes it reads are unchanged: a bare code, a failed test, a compiler error, a panic.
  assert.match(scansModule.failureDetail({ stderr: " ERR_PNPM_RECURSIVE_EXEC_FIRST_FAIL  Command failed\n    at x\n" }), /^ ERR_PNPM_RECURSIVE_EXEC_FIRST_FAIL/);
  assert.match(scansModule.failureDetail({ stdout: "x\ntest foo ... FAILED\ny\n" }), /^test foo \.\.\. FAILED/);
  assert.match(scansModule.failureDetail({ stderr: "noise\nerror[E0308]: mismatched types\n" }), /^error\[E0308\]: mismatched types/);
});

test("E2E L9-01: a failed cargo-audit scan names the vulnerable crate and advisory first, not the unmaintained warnings printed after it", () => {
  const block = (crate, version, id, warning) => `Crate:     ${crate}\nVersion:   ${version}\n${warning ? `Warning:   ${warning}\n` : ""}Title:     t\nDate:      2026-02-03\nID:        ${id}\nURL:       https://rustsec.org/advisories/${id}\n`;
  const stdout = [block("bytes", "1.10.1", "RUSTSEC-2026-0007"), ...["a", "b", "c", "d", "e"].map((c, i) => block(`unic-${c}`, "0.9.0", `RUSTSEC-2025-000${i}`, "unmaintained"))].join("\n") + "\n";
  const stderr = "      Loaded 1352 security advisories (from /db)\nerror: 1 vulnerability found!\nwarning: 5 allowed warnings found\n";
  const detail = scansModule.failureDetail({ status: 1, stdout, stderr });
  assert.match(detail, /vulnerable: bytes 1\.10\.1 RUSTSEC-2026-0007/, detail);
  assert.ok(detail.indexOf("vulnerable: bytes") < detail.indexOf("error: 1 vulnerability found"), "the vulnerable crate leads");
  assert.doesNotMatch(detail, /vulnerable: unic-/, "a warning-only advisory is not named as the vulnerability");
  // Warning-only output (no vulnerability block) adds nothing.
  assert.doesNotMatch(scansModule.failureDetail({ status: 1, stdout: block("x", "1", "RUSTSEC-2020-0001", "unmaintained"), stderr: "error: something\n" }), /vulnerable:/);
});

test("E2E L9-02: a missing cargo-deny or cargo-audit says the required tool is missing, like actionlint does", () => {
  for (const sub of ["audit", "deny"]) {
    const stderr = `error: no such command: \`${sub}\`\n\n\thelp: a command with a similar name exists: \`add\`\n\thelp: view all installed commands with \`cargo --list\`\n`;
    const detail = scansModule.failureDetail({ status: 101, stdout: "", stderr });
    assert.match(detail, new RegExp(`^required tool cargo-${sub} is missing or not runnable \\(cargo has no \`${sub}\` subcommand\\); a required scan is never skipped \\|`), detail);
  }
  // Other cargo subcommand errors and a real audit failure are not rewritten.
  assert.doesNotMatch(scansModule.failureDetail({ status: 101, stderr: "error: no such command: `clippy`\n" }), /required tool/);
  assert.doesNotMatch(scansModule.failureDetail({ status: 1, stdout: "ID: RUSTSEC-1\n", stderr: "error: 1 vulnerability found!\n" }), /required tool/);
});

test("E2E L9-04: a pnpm audit that cannot reach the registry names the failure, not the last stack frames", () => {
  const stdout = [
    "[WARN] POST https://registry.npmjs.org/-/npm/v1/security/advisories/bulk error (ECONNREFUSED). Will retry in 10 seconds. 2 retries left.",
    "[ERROR] fetch failed", "", "TypeError: fetch failed",
    "    at Object.processResponse (file:///x/pnpm.mjs:82959:20)", "    at file:///x/pnpm.mjs:83340:23", "    at node:internal/process/task_queues:151:7",
    "    at AsyncResource.runInAsyncScope (node:async_hooks:214:14)", "    at AsyncResource.runMicrotask (node:internal/process/task_queues:148:8)", "    at process.processTicksAndRejections (node:internal/process/task_queues:105:5)",
  ].join("\n");
  const detail = scansModule.failureDetail({ status: 1, stdout, stderr: "" });
  assert.match(detail, /\[ERROR\] fetch failed \| TypeError: fetch failed/, detail);
  assert.match(detail, /ECONNREFUSED/, detail);
});

// ---- B1: ci/gate.config.json npm.<unit>.requiresBroker ---------------------------------------------------------------------------------------------------------

test("B1: declaredBrokerCall reads { reason } only; whitespace is collapsed, a long reason is cut, anything else is a problem or no declaration", () => {
  const { declaredBrokerCall } = scansModule;
  assert.deepEqual(declaredBrokerCall("app", { reason: "  runs\n  verify-local.mjs  " }), { call: { tool: "rustright", via: ["test"], command: "ci/gate.config.json npm.app.requiresBroker: runs verify-local.mjs", declared: true } });
  const long = declaredBrokerCall("app", { reason: "x".repeat(500) }).call.command;
  assert.equal(long, `ci/gate.config.json npm.app.requiresBroker: ${"x".repeat(400)}...`);
  for (const none of [undefined, null, false]) assert.deepEqual(declaredBrokerCall("app", none), {}, String(none));
  for (const bad of [true, 0, "yes", [], {}, { reason: "" }, { reason: "   " }, { reason: 7 }, { reason: null }, [{ reason: "x" }], { Reason: "x" }, { why: "x" }]) {
    const r = declaredBrokerCall("app", bad);
    assert.equal(r.call, undefined, JSON.stringify(bad));
    assert.match(r.problem, /^ci\/gate\.config\.json npm\.app\.requiresBroker is ignored: it must be \{ "reason": /, JSON.stringify(bad));
  }
});

test("B1: planScans marks a declared unit's test:npm scan; the script chain's own finding wins; a bad declaration plans the scan unmarked with a note; other settings are unaffected", () => {
  const files = { "package.json": '{"name":"app","license":"MIT","scripts":{"test":"node -e \\"require(\'./verify-local.mjs\')\\""}}', "src/a.ts": "" };
  const declare = (requiresBroker, extra = {}) => planFor(["src/a.ts"], files, { ...pnpmUnit, packageFeatures: { app: { requiresBroker, ...extra } } }).plan;
  const marked = scanOf(declare({ reason: "verify-local.mjs spawns rustright cargo test" }), "test:npm:app");
  assert.deepEqual(marked.brokerCall, { tool: "rustright", via: ["test"], command: "ci/gate.config.json npm.app.requiresBroker: verify-local.mjs spawns rustright cargo test", declared: true });
  assert.deepEqual([marked.tool, marked.args], ["pnpm", ["--dir", ".", "run", "test"]], "the scan itself is unchanged");
  assert.equal(scanOf(planFor(["src/a.ts"], files, pnpmUnit).plan, "test:npm:app").brokerCall, undefined, "no declaration, no script that shows the call: unmarked");
  const bad = declare({ reason: "" });
  assert.equal(scanOf(bad, "test:npm:app").brokerCall, undefined);
  assert.ok(bad.notes.some((n) => /^ci\/gate\.config\.json npm\.app\.requiresBroker is ignored: /.test(n)), bad.notes.join("\n"));
  assert.ok(!declare({ reason: "x" }).notes.some((n) => /requiresBroker/.test(n)), "a good declaration adds no note");
  const quiet = declare({ reason: "x" }, { quietTests: true });
  assert.equal(scanOf(quiet, "test:npm:app").quiet, true, "quietTests still applies");
  assert.equal(scanOf(quiet, "test:npm:app").brokerCall.declared, true);
  const shown = planFor(["src/a.ts"], { ...files, "package.json": '{"name":"app","license":"MIT","scripts":{"test":"rustright cargo test"}}' }, { ...pnpmUnit, packageFeatures: { app: { requiresBroker: { reason: "x" } } } }).plan;
  assert.deepEqual(scanOf(shown, "test:npm:app").brokerCall, { tool: "rustright", via: ["test"], command: "rustright cargo test" }, "what the scripts show is reported as the scripts show it");
});

test("pnpm-audit runs the consumer's own declared policy, never a weaker one; with none declared, every dependency at every severity", () => {
  const scanArgs = (pkg) => planFor(["package.json"], { "package.json": JSON.stringify(pkg), "pnpm-lock.yaml": "lockfileVersion: '9.0'\n" }, { rustUnits: [], npmUnits: [{ name: "app", dir: "." }] }).plan.scans.find((s) => s.id === "pnpm-audit")?.args;
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { "deps:audit": "pnpm audit --prod" } }), ["audit", "--prod"], "RightSites' policy: production dependencies, every severity");
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { audit: "pnpm audit --audit-level=moderate" } }), ["audit", "--audit-level", "moderate"]);
  assert.deepEqual(scanArgs({ name: "app", license: "MIT" }), ["audit"], "no declared policy: all dependencies, all severities");
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { audit: "pnpm audit --prod && curl evil" } }), ["audit"], "anything but plain flags is not a policy");
  // Several declarations: the strictest wins, whatever their order.
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { quick: "pnpm audit --prod --audit-level high", strict: "pnpm audit" } }), ["audit"], "a later full audit is not hidden by an earlier narrow one");
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { strict: "pnpm audit", quick: "pnpm audit --prod --audit-level high" } }), ["audit"]);
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { a: "pnpm audit --prod --audit-level high", b: "pnpm audit --prod --audit-level moderate" } }), ["audit", "--prod", "--audit-level", "moderate"], "same scope, lowest level");
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { a: "pnpm audit --prod", b: "pnpm audit --dev --audit-level critical" } }), ["audit"], "different scopes: every dependency; one without a level: every severity");
  assert.deepEqual(scanArgs({ name: "app", license: "MIT", scripts: { a: "pnpm audit --audit-level=critical", b: "pnpm audit --prod && curl evil" } }), ["audit", "--audit-level", "critical"], "a non-policy script declares nothing");
});

test("tool version probes run outside the repository with pnpm hooks and corepack auto-pinning off; the scans themselves keep their own roots", async () => {
  const { fs, plan } = planFor(["package.json"], { "package.json": '{"name":"app","license":"MIT"}', "pnpm-lock.yaml": "lockfileVersion: '9.0'\n" }, { rustUnits: [], npmUnits: [{ name: "app", dir: "." }] });
  const calls = [];
  const base = fakeSpawn();
  const spawn = (command, args, options = {}) => { calls.push({ command: path.basename(command), args, cwd: options.cwd, env: options.env ?? {} }); return base(command, args, options); };
  await runScans(plan, deps({ ...fs, spawn, probeDir: "/neutral/probe" }));
  const probes = calls.filter((c) => c.args.length === 1 && /version/.test(c.args[0]));
  assert.ok(probes.some((c) => c.command === "pnpm"), "pnpm was probed");
  for (const p of probes) {
    assert.equal(p.cwd, "/neutral/probe", `${p.command} probe runs outside the repository`);
    assert.equal(p.env.npm_config_ignore_pnpmfile, "true"); assert.equal(p.env.pnpm_config_ignore_pnpmfile, "true");
    assert.equal(p.env.npm_config_ignore_scripts, "true"); assert.equal(p.env.COREPACK_ENABLE_AUTO_PIN, "0");
  }
  // Positive control: the audit scan itself still runs in the repository's content root.
  const audit = calls.find((c) => c.command === "pnpm" && c.args[0] === "audit");
  assert.ok(audit && audit.cwd.startsWith(CONTENT), "the scan runs where its lockfile is");
});

test("cargoLiveRoot: class B cargo scans take the cargoLive root, class A cargo scans keep the content root (the snapshot), the plan records it and says why, and the rustright probe runs in the checkout", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], {}, { cargoLiveRoot: "/primary/checkout" });
  for (const s of plan.scans.filter((x) => x.tool === "rustright")) assert.equal(s.root, s.class === "B" ? "cargoLive" : "live", s.id);
  assert.ok(plan.scans.some((x) => x.tool === "rustright" && x.class === "A") && plan.scans.some((x) => x.tool === "rustright" && x.class === "B"));
  assert.equal(plan.roots.cargoLiveRoot, "/primary/checkout");
  assert.ok(plan.notes.some((n) => /broker host: class A cargo scans run in the snapshot as carried read-only requests, class B compiles .* primary checkout \/primary\/checkout/.test(n)), plan.notes.join(" | "));
  const calls = [];
  const base = fakeSpawn();
  const spawn = (command, args, options = {}) => { calls.push({ command: path.basename(command), args, cwd: options.cwd }); return base(command, args, options); };
  await runScans(plan, deps({ ...fs, spawn, probeDir: "/neutral/probe" }), { classes: ["A"] });
  const cargoCalls = calls.filter((c) => c.command === "rustright");
  assert.ok(cargoCalls.length > 0, "rustright ran");
  const inCheckout = (c) => norm(c.cwd) === "/primary/checkout" || norm(c.cwd).startsWith("/primary/checkout/"); // norm: Windows joins with a backslash (rightkit#1262)
  const compiles = (c) => ["check", "clippy", "test", "rustdoc"].includes(c.args[1]);
  for (const c of cargoCalls) assert.equal(inCheckout(c), c.args.includes("--version") || compiles(c), `${c.args.join(" ")} ran in ${c.cwd}: only the client's version probe and class B compiles start in the checkout; every class A scan runs in the snapshot`);
  const without = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]).plan;
  for (const s of without.scans.filter((x) => x.tool === "rustright")) assert.equal(s.root, "live", s.id);
  assert.equal(without.roots.cargoLiveRoot, undefined);
});

test("locked package listings run in the content root (the snapshot, never the checkout) on a broker host and through cargo on direct hosts", async () => {
  const broker = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], {}, { cargoLiveRoot: "/primary/checkout", tier: "release" });
  const packageLists = broker.plan.scans.filter((s) => s.id.startsWith("cargo-package-list"));
  assert.ok(packageLists.length > 0, "the plan has a package-list scan");
  for (const s of packageLists) {
    assert.equal(s.deferred, undefined, s.id);
    assert.equal(s.root, "live");
    assert.equal(s.tool, "rustright");
    assert.ok(s.args.includes("--locked"));
  }
  const calls = [];
  const base = fakeSpawn();
  const spawn = (command, args, options = {}) => { calls.push({ command, args, cwd: options.cwd }); return base(command, args, options); };
  const result = await runScans(broker.plan, deps({ ...broker.fs, spawn }), { classes: ["A"] });
  const row = result.scans.find((s) => s.id === "cargo-package-list:foo");
  assert.equal(row.status, "pass");
  const listing = calls.find((c) => c.args.includes("package") && c.args.includes("--list"));
  assert.ok(listing, "the package listing was executed, not deferred");
  assert.equal(path.basename(listing.command), "rustright");
  assert.ok(!norm(listing.cwd).startsWith("/primary/checkout"), `the listing ran in ${listing.cwd}, not the checkout`); // norm: Windows joins with a backslash (rightkit#1262)
  const refused = await runScans(broker.plan, deps({ ...broker.fs, spawn: fakeSpawn({ failing: ["package"] }) }), { classes: ["A"] });
  assert.equal(refused.ok, false);
  assert.equal(refused.scans.find((s) => s.id === "cargo-package-list:foo").status, "fail", "a broker refusal blocks instead of becoming a deferral or a pass");
  const direct = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], {}, { tier: "release" });
  const plain = direct.plan.scans.find((s) => s.id === "cargo-package-list:foo");
  assert.equal(plain.deferred, undefined, "a direct host runs the package list");
  const plainResult = await runScans(direct.plan, deps({ ...direct.fs }), { classes: ["A"] });
  assert.equal(plainResult.scans.find((s) => s.id === "cargo-package-list:foo").status, "pass");
  // GB-83: the compile tier (no tier) plans the same package list, broker host or not; the tier decides only the app's release rules.
  const compile = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], {}, { cargoLiveRoot: "/primary/checkout" });
  assert.deepEqual(compile.plan.scans.filter((s) => s.id.startsWith("cargo-package-list")).map((s) => s.id), ["cargo-package-list:foo"]);
});

test("[GB-83] rule tiers: the deterministic scan inventory is the same at the compile and release tiers (shellcheck, actionlint's shellcheck requirement, the locked package list); an unknown tier throws", () => {
  const files = { "deploy/release.sh": "#!/bin/sh\necho hi\n", ".github/workflows/ci.yml": "on: push\njobs: {}\n", "crates/foo/src/lib.rs": "", "crates/foo/Cargo.toml": "[package]\nname = \"foo\"\n" };
  const compile = planFor(Object.keys(files), files, { all: true }).plan;
  const release = planFor(Object.keys(files), files, { all: true, tier: "release" }).plan;
  assert.ok(compile.scans.find((s) => s.id === "shellcheck"), "a shell defect fails before compile at the compile tier too");
  assert.deepEqual(compile.scans.find((s) => s.id === "actionlint").requires, ["shellcheck"]);
  assert.ok(compile.scans.some((s) => s.id === "cargo-package-list:foo"));
  assert.ok(!compile.notes.some((n) => /compile tier: shellcheck/.test(n)), "no silent tier omission is announced");
  assert.deepEqual(compile.scans.map((s) => s.id).sort(), release.scans.map((s) => s.id).sort(), "dev/test/package/qualify plan identical deterministic Class A IDs");
  assert.deepEqual(release.scans.find((s) => s.id === "actionlint").requires, ["shellcheck"]);
  assert.throws(() => planFor(Object.keys(files), files, { all: true, tier: "patch" }), /tier must be compile or release/);
});

test("the rustright probe runs where its scan runs (the client refuses a directory outside a Cargo workspace in a repository); every other probe stays outside the repository (rightkit#1215)", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml", "package.json"], { "package.json": '{"name":"app","license":"MIT"}', "pnpm-lock.yaml": "lockfileVersion: '9.0'\n" }, { npmUnits: [{ name: "app", dir: "." }] });
  const calls = [];
  const base = fakeSpawn();
  const spawn = (command, args, options = {}) => { calls.push({ command: path.basename(command), args, cwd: options.cwd }); return base(command, args, options); };
  await runScans(plan, deps({ ...fs, spawn, probeDir: "/neutral/probe" }));
  const rustright = calls.find((c) => c.command === "rustright" && c.args.join(" ") === "cargo --version");
  assert.ok(rustright, "rustright was probed");
  assert.notEqual(rustright.cwd, "/neutral/probe");
  assert.ok(rustright.cwd === LIVE || rustright.cwd.startsWith(LIVE + path.sep) || rustright.cwd === CONTENT || rustright.cwd.startsWith(CONTENT + path.sep), `the probe ran in the scanned tree, not ${rustright.cwd}`);
  for (const p of calls.filter((c) => c.command !== "rustright" && c.args.length === 1 && /version/.test(c.args[0]))) assert.equal(p.cwd, "/neutral/probe", `${p.command} probe stays outside the repository`);
});

test("broker shim probe: with cargoCommand [\"cargo\"] and cargoLiveRoot, the cargo --version probe runs in the primary checkout, while pnpm's probe stays in the neutral directory", async () => {
  const files = { "package.json": '{"name":"app","license":"MIT"}', "pnpm-lock.yaml": "lockfileVersion: '9.0'\n" };
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml", "package.json"], files, { npmUnits: [{ name: "app", dir: "." }], cargoLiveRoot: "/primary/checkout", cargoCommand: ["cargo"] });
  assert.ok(plan.scans.some((s) => s.tool === "cargo"), "the cargo scans run the plain cargo shim");
  const calls = [];
  const base = fakeSpawn();
  const spawn = (command, args, options = {}) => { calls.push({ command: path.basename(command), args, cwd: options.cwd }); return base(command, args, options); };
  await runScans(plan, deps({ ...fs, spawn, probeDir: "/neutral/probe" }), { classes: ["A"] });
  const cargoProbe = calls.find((c) => c.command === "cargo" && c.args.length === 1 && c.args[0] === "--version");
  assert.ok(cargoProbe, "cargo was probed");
  assert.ok(norm(cargoProbe.cwd) === "/primary/checkout" || norm(cargoProbe.cwd).startsWith("/primary/checkout/"), `the cargo probe ran in ${cargoProbe.cwd}, not the neutral directory`); // norm: Windows joins with a backslash (rightkit#1262)
  const pnpmProbe = calls.find((c) => c.command === "pnpm" && c.args.length === 1 && c.args[0] === "--version");
  assert.ok(pnpmProbe, "pnpm was probed");
  assert.equal(pnpmProbe.cwd, "/neutral/probe", "pnpm's probe stays outside the repository");
});

test("shellcheck: every tracked .sh/.bash script is a class A scan; a zsh script is left to its own shell", () => {
  const files = { "deploy/release.sh": "#!/usr/bin/env bash\necho hi\n", "tools/x.bash": "#!/bin/bash\n", "spikes/run-all.sh": "#!/bin/zsh\necho z\n" };
  const { plan } = planFor(Object.keys(files), files, { all: true, tier: "release" });
  const scan = plan.scans.find((s) => s.id === "shellcheck");
  assert.equal(scan.class, "A");
  assert.deepEqual(scan.args.filter((a) => !a.startsWith("--")), ["deploy/release.sh", "tools/x.bash"]);
});

// SellRight's own scripts (original bytes, red, repaired and the disable-comment positive control) run through the real
// rightkit-gate check in rightkit-gate.test.mjs ("class A ShellCheck: ..."); these hold the version pin itself.
test("shellcheck version pin: class A accepts only PINNED_SCAN_TOOLS.shellcheck, reads it past the banner, and a wrong version fails TOOL_VERSION in the scan and in actionlint, never passing or skipping", async () => {
  assert.equal(PINNED_SCAN_TOOLS.shellcheck, "0.11.0");
  assert.equal(pinnedVersionProblem("shellcheck", "shellcheck 0.11.0"), null);
  assert.match(pinnedVersionProblem("shellcheck", "shellcheck 0.10.0"), /found "shellcheck 0\.10\.0", class A requires shellcheck 0\.11\.0/);
  assert.match(pinnedVersionProblem("shellcheck", null), /no readable version/);
  assert.equal(pinnedVersionProblem("actionlint", "1.0.0"), null, "a tool with no pin is not judged here");
  const files = { "deploy/release.sh": "#!/bin/sh\necho hi\n", ".github/workflows/ci.yml": "on: push\njobs: {}\n" };
  const { fs, plan } = planFor(Object.keys(files), files, { all: true, tier: "release" });
  const good = await runScans(plan, deps({ ...fs }));
  assert.equal(good.ok, true, JSON.stringify(scanFailures(good)));
  assert.equal(good.toolVersions.shellcheck, "shellcheck 0.11.0", "the version, not the banner's first line");
  for (const [label, version] of [["older", "0.10.0"], ["newer", "0.12.0"], ["a build string", "0.11.0-dirty"]]) {
    const log = [];
    const bad = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log, shellcheckVersion: version }) }));
    assert.equal(bad.ok, false, label);
    for (const id of ["shellcheck", "actionlint"]) {
      const row = bad.scans.find((r) => r.id === id);
      assert.equal(row.status, "fail", `${label} ${id}`);
      assert.equal(row.code, "TOOL_VERSION", `${label} ${id}`);
      assert.match(row.detail, /class A requires shellcheck 0\.11\.0/);
    }
    assert.ok(bad.scans.find((r) => r.id === "shellcheck").detail.includes(`found "shellcheck ${version}"`), label);
    assert.equal(log.filter((l) => /shellcheck|actionlint/.test(l[0]) && !l.some((a) => /version/.test(a))).length, 0, `${label}: neither analyzer ran`);
  }
});

test("shellcheck version pin: a cached pass never admits another version, and the version keys the cache (actionlint's by its shellcheck too)", async () => {
  const files = { "deploy/release.sh": "#!/bin/sh\necho hi\n", ".github/workflows/ci.yml": "on: push\njobs: {}\n" };
  const { fs, plan } = planFor(Object.keys(files), files, { all: true, tier: "release" });
  const cache = memCache(() => "digest-1");
  const first = await runScans(plan, deps({ ...fs, cache }));
  assert.equal(first.ok, true, JSON.stringify(scanFailures(first)));
  const keys = [...cache.store.keys()];
  const second = await runScans(plan, deps({ ...fs, cache }));
  assert.ok(second.cacheHits.includes("shellcheck") && second.cacheHits.includes("actionlint"), "the pinned version hits");
  const wrong = await runScans(plan, deps({ ...fs, cache, spawn: fakeSpawn({ shellcheckVersion: "0.10.0" }) }));
  assert.deepEqual(wrong.cacheHits.filter((id) => id === "shellcheck" || id === "actionlint"), [], "a cached pass is not a pass under another analyzer");
  assert.equal(wrong.scans.find((r) => r.id === "shellcheck").code, "TOOL_VERSION");
  const key = (id, toolVersion) => scanCacheKey({ id, command: plan.scans.find((s) => s.id === id).command, toolVersion, env: {}, inheritedEnv: inheritedEnvDigest({}), digest: "digest-1" });
  const bound = (tool, version) => `${version}@${toolBytesDigest(tool)}`; // RA-18: the enrolled file's digest keys the cache with its version
  assert.ok(keys.includes(key("shellcheck", bound("shellcheck", "shellcheck 0.11.0"))), "shellcheck's key carries its version and the digest of the file that ran");
  assert.ok(keys.includes(key("actionlint", `${bound("actionlint", "actionlint 1.0.0")} + ${bound("shellcheck", "shellcheck 0.11.0")}`)), "actionlint's key carries the shellcheck it runs");
  assert.notEqual(key("shellcheck", bound("shellcheck", "shellcheck 0.11.0")), key("shellcheck", bound("shellcheck", "shellcheck 0.10.0")));
});

// ---- class A order (Adrian, 2026-10-27: class A is everything mechanical and deterministic, before any compile) -----------------------------

test("order, by the actual spawn log: class A before compiles and tests; a red class A starts no class B", async () => {
  const extra = { "packages/p/package.json": '{"name":"p","license":"MIT","scripts":{"test":"node --test"}}', "packages/p/tsconfig.json": "{}" };
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml", "packages/p/package.json"], extra, { npmUnits: [{ name: "p", dir: "packages/p" }] });
  const kindOf = (call) => {
    const text = call.join(" ");
    // A compile: cargo check / clippy / rustdoc / test. cargo-deny's `check`, cargo-audit and cargo metadata are class A content checks.
    if (/\b(deny|audit|metadata|package)\b/.test(text)) return null;
    if (/\bclippy\b|\bcheck\b|\brustdoc\b|cargo(?:\s+\S+)*\s+test\b/.test(text) && /rustright|cargo/.test(call[0] + " " + (call[1] ?? ""))) return "compile";
    if (/--dir packages\/p run test/.test(text)) return "test";
    if (/\btsc\b/.test(text)) return "typecheck";
    return null;
  };
  const green = [];
  const ok = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log: green }) }));
  assert.equal(ok.ok, true, JSON.stringify(scanFailures(ok)));
  const order = green.map(kindOf).filter(Boolean);
  const firstCompile = order.indexOf("compile");
  assert.ok(firstCompile > 0, `a compile ran: ${order.join(",")}`);
  assert.ok(order.indexOf("test") > firstCompile, `the class B test ran after compile: ${order.join(",")}`);
  assert.ok(order.lastIndexOf("typecheck") < firstCompile, `typecheck ran before the first compile: ${order.join(",")}`);
  assert.ok(order.indexOf("typecheck") < order.indexOf("test"), `content checks ran before the tests: ${order.join(",")}`);
  assert.deepEqual(ok.scans.find((r) => r.id === "test:npm:p").results, { runner: "node:test", tests: 3, pass: 3, fail: 0, skipped: 0, todo: 0 });
  // A red class A content check: no compile or test is spawned at all.
  const red = [];
  const failed = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log: red, failing: ["tsc"] }) }));
  assert.equal(failed.ok, false);
  assert.deepEqual(red.map(kindOf).filter((k) => k === "compile" || k === "test"), [], "no class B work after a red class A check");
  assert.ok(failed.scans.filter((r) => r.class === "B").every((r) => r.status === "not-run"), "every class B row is not-run");
});

test("a test scan that passes without a runner summary, or executes no test, fails; a cached test pass without counts runs again", async () => {
  const extra = { "packages/p/package.json": '{"name":"p","license":"MIT","scripts":{"test":"node --test"}}' };
  const { fs, plan } = planFor(["packages/p/package.json"], extra, { rustUnits: [], npmUnits: [{ name: "p", dir: "packages/p" }] });
  const quiet = (stdout) => (command, args) => (args.includes("test") ? { status: 0, stdout, stderr: "" } : fakeSpawn()(command, args));
  const silent = await runScans(plan, deps({ ...fs, spawn: quiet("") }));
  assert.equal(silent.scans.find((r) => r.id === "test:npm:p").code, "NO_TEST_SUMMARY");
  const empty = await runScans(plan, deps({ ...fs, spawn: quiet("ℹ tests 0\nℹ pass 0\nℹ fail 0\nℹ skipped 0\n") }));
  assert.equal(empty.scans.find((r) => r.id === "test:npm:p").code, "NO_TESTS");
  // Every test skipped (D17): ran tests, passed none: a failure, never a pass.
  const skipped = await runScans(plan, deps({ ...fs, spawn: quiet("ℹ tests 2\nℹ pass 0\nℹ fail 0\nℹ skipped 2\n") }));
  const row = skipped.scans.find((r) => r.id === "test:npm:p");
  assert.equal(row.code, "ALL_SKIPPED");
  assert.match(row.detail, /2 skipped/);
  // A pre-existing cached all-skipped "pass" is not evidence: the scan runs again and fails.
  const seeded = memCache(() => "d");
  const seededFirst = await runScans(plan, deps({ ...fs, cache: seeded }));
  for (const [key, entry] of seeded.store) if (entry?.row?.id === "test:npm:p") seeded.store.set(key, { ...entry, row: { ...entry.row, results: { runner: "node:test", tests: 2, pass: 0, fail: 0, skipped: 2, todo: 0 } } });
  assert.equal(seededFirst.ok, true);
  const again = await runScans(plan, deps({ ...fs, cache: seeded, spawn: quiet("ℹ tests 2\nℹ pass 0\nℹ fail 0\nℹ skipped 2\n") }));
  const rerun = again.scans.find((r) => r.id === "test:npm:p");
  assert.notEqual(rerun.cached, true, "the cached all-skipped row was not reused");
  assert.equal(rerun.code, "ALL_SKIPPED");
  // A wrapper that exits 0 while its summary reports a failed test fails too, fresh or cached alike.
  const lying = await runScans(plan, deps({ ...fs, spawn: quiet("ℹ tests 3\nℹ pass 2\nℹ fail 1\nℹ skipped 0\n") }));
  assert.equal(lying.scans.find((r) => r.id === "test:npm:p").code, "SUMMARY_FAILED");

  const cache = memCache(() => "d");
  cache.store.set("stale", null);
  const first = await runScans(plan, deps({ ...fs, cache }));
  assert.equal(first.ok, true, JSON.stringify(scanFailures(first)));
  for (const entry of cache.store.values()) if (entry?.row?.id === "test:npm:p") delete entry.row.results;
  const log = [];
  const second = await runScans(plan, deps({ ...fs, cache, spawn: fakeSpawn({ log }) }));
  assert.ok(!second.cacheHits.includes("test:npm:p"), "a cached test pass without its counts is not reused");
  assert.ok(log.some((c) => c.join(" ").includes("--dir packages/p run test")));
});

test("a scan that hangs is killed at its time limit and fails closed with its name (actionlint on the Dell, 2026-10-27); spawned children get no stdin", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const target = plan.scans.find((s) => s.id === "cargo-deny");
  assert.ok(target, "a tool scan to hang");
  const timed = { ...plan, scans: plan.scans.map((s) => (s.id === target.id ? { ...s, timeoutMs: 50 } : s)) };
  const hang = (command, args, options = {}) => {
    if (args.length === 1 && /version/.test(args[0])) return fakeSpawn()(command, args);
    if (args.includes("deny") && args.includes("check")) {
      return new Promise((resolve) => options.signal.addEventListener("abort", () => resolve({ status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true }), { once: true }));
    }
    return fakeSpawn()(command, args);
  };
  const started = Date.now();
  const result = await runScans(timed, deps({ ...fs, spawn: hang }));
  const row = result.scans.find((r) => r.id === target.id);
  assert.equal(row.status, "fail");
  assert.equal(row.code, "TIMEOUT");
  assert.match(row.detail, new RegExp(`${target.id.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")} ran longer than`));
  assert.ok(Date.now() - started < 5000, "the run ended");
  assert.equal(result.ok, false);
  assert.equal(scansModule.scanTimeoutMs({ tool: "actionlint", class: "A" }), 5 * 60_000);
  assert.equal(scansModule.scanTimeoutMs({ class: "B" }), 60 * 60_000);
  assert.equal(scansModule.scanTimeoutMs({ class: "A" }, { scanTimeoutMs: 1234 }), 1234);
});

test("the async spawn gives children a closed stdin: a tool that reads stdin sees end of input instead of blocking", async () => {
  const r = await scansModule.defaultSpawnAsync(process.execPath, ["-e", "let n=0;process.stdin.on('data',d=>n+=d.length);process.stdin.on('end',()=>{console.log('eof',n)})"], { env: process.env });
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /eof 0/);
});

test("an oversized run: script fails actionlint's scan before actionlint starts (rhysd/actionlint#702: it deadlocks on scripts over the pipe buffer)", async () => {
  const big = "x".repeat(4000);
  const wf = `on: push\njobs:\n  a:\n    runs-on: ubuntu-24.04\n    steps:\n      - run: |\n          echo start\n          echo ${big}\n      - name: small\n        run: |\n          echo ok\n`;
  assert.deepEqual(scansModule.oversizedRunScripts(wf, ".github/workflows/w.yml", 3800), [`.github/workflows/w.yml:6 ${Buffer.byteLength(`echo start\necho ${big}\n`)} bytes`]);
  assert.deepEqual(scansModule.oversizedRunScripts(wf.replace(big, "short"), ".github/workflows/w.yml", 3800), []);
  const { fs, plan } = planFor([".github/workflows/w.yml"], { ".github/workflows/w.yml": wf });
  const scan = plan.scans.find((s) => s.id === "actionlint");
  assert.equal(scan.runScriptLimit.bytes, 3800);
  const log = [];
  const result = await runScans(plan, deps({ ...fs, spawn: fakeSpawn({ log }) }));
  const row = result.scans.find((r) => r.id === "actionlint");
  assert.equal(row.status, "fail");
  assert.equal(row.code, "RUN_SCRIPT_TOO_LARGE");
  assert.match(row.detail, /w\.yml:6 \d+ bytes/);
  assert.ok(!log.some((c) => path.basename(c[0]).startsWith("actionlint") && !c.includes("-version")), "actionlint was never started on the oversized workflow");
});


test("after a red class A content check, quiet class B suites never run (not even without a lease)", async () => {
  const pkg = { "package.json": '{"name":"app","license":"MIT","scripts":{"test":"node --test"}}', "src/a.ts": "" };
  const { fs, plan } = planFor(["src/a.ts"], pkg, { npmUnits: [{ name: "app", dir: "." }], packageFeatures: { app: { quietTests: true } } });
  assert.ok(plan.scans.some((s) => s.class === "B" && s.quiet), "the fixture plans a quiet class B suite");
  const spawned = [];
  const base = fakeSpawn();
  const spawn = async (command, args, options) => { spawned.push(args.join(" ")); if (args.includes("audit")) return { status: 1, stdout: "", stderr: "vulnerable" }; return base(command, args, options); };
  let acquired = 0;
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), quietLane: { acquire: async () => { acquired += 1; return { id: "q", env: {} }; }, release: async () => {} } });
  assert.equal(result.ok, false);
  assert.equal(acquired, 0, "no lease taken for a suite that will not run");
  assert.ok(!spawned.some((a) => /\brun test\b/.test(a)), `the quiet suite did not run: ${spawned.join(" | ")}`);
  assert.ok(result.scans.some((r) => r.id.startsWith("test:npm:") && r.status === "not-run"));
});

test("a hung tool version probe is bounded: it reads as unavailable instead of holding the lane or a quiet lease", async () => {
  const pkg = { "package.json": '{"name":"app","license":"MIT","scripts":{"test":"node --test"}}', "src/a.ts": "" };
  const { fs, plan } = planFor(["src/a.ts"], pkg, { npmUnits: [{ name: "app", dir: "." }], packageFeatures: { app: { quietTests: true } } });
  const base = fakeSpawn();
  const spawn = (command, args, options) => (args.length === 1 && args[0] === "--version" && /pnpm/.test(String(command))
    ? new Promise((resolve) => options?.signal?.addEventListener("abort", () => resolve({ status: null, stdout: "", stderr: "", error: new Error("aborted") }), { once: true }))
    : base(command, args, options));
  const started = Date.now();
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), probeTimeoutMs: 200, quietLane: { acquire: async () => ({ id: "q", env: {} }), release: async () => {} } });
  assert.ok(Date.now() - started < 10_000, "the stalled probe did not hold the run");
  assert.equal(result.ok, false, "a tool that cannot be probed fails its scans");
});

test("generated-docs: deferred when only the submitted copy exists, run from the live checkout under full class A (liveExecution)", () => {
  const files = { "scripts/generate-index.mjs": "", "Cargo.toml": "[workspace]\n" };
  const fs = fakeFs(files, files);
  const deferred = planScans({ changed: ["Cargo.toml"], contentRoot: LIVE, liveRoot: LIVE, ...fs, platform: "win32" });
  assert.match(scanOf(deferred, "generated-docs")?.deferred ?? "", /trusted-root run/);
  const live = planScans({ changed: ["Cargo.toml"], contentRoot: LIVE, liveRoot: LIVE, ...fs, platform: "win32", liveExecution: true });
  assert.equal(scanOf(live, "generated-docs")?.deferred, undefined);
});

test("a failing scan keeps its complete output in scanLogDir and its row names the file", async () => {
  const extra = { "packages/p/package.json": '{"name":"p","license":"MIT","scripts":{"test":"node --test"}}' };
  const { fs: ffs, plan } = planFor(["packages/p/package.json"], extra, { rustUnits: [], npmUnits: [{ name: "p", dir: "packages/p" }] });
  const long = "x".repeat(5000) + "\nTHE REAL ASSERTION: expected 1\n";
  const spawn = (command, args) => (args.includes("test") ? { status: 1, stdout: long, stderr: "" } : fakeSpawn()(command, args));
  const dir = fsModule.mkdtempSync(path.join(os.tmpdir(), "rk-scan-logs-"));
  try {
    const result = await runScans(plan, { ...deps({ ...ffs, spawn }), scanLogDir: dir });
    const row = result.scans.find((r) => r.id === "test:npm:p");
    assert.equal(row.status, "fail");
    assert.ok(row.log && fsModule.readFileSync(row.log, "utf8").includes("THE REAL ASSERTION: expected 1"), "the full output is on disk");
    assert.match(row.detail, /full output: /);
  } finally { fsModule.rmSync(dir, { recursive: true, force: true }); }
});

test("scriptBuildCall: pnpm's -w is a flag (pnpm -w build builds), npm's -w takes a value (joint plan step 4)", async () => {
  const { scriptBuildCall } = await import("./deterministic-scans.mjs");
  assert.equal(scriptBuildCall({ test: "pnpm -w build && node --test" })?.command, "pnpm -w build");
  assert.equal(scriptBuildCall({ test: "pnpm -w run build:all && vitest run" })?.command, "pnpm -w run build:all");
  assert.equal(scriptBuildCall({ test: "pnpm -w test" }), null);
  assert.equal(scriptBuildCall({ test: "npm -w packages/web run build && node --test" })?.command, "npm -w packages/web run build");
  assert.equal(scriptBuildCall({ test: "npm -w build test" }), null);
});

test("per-unit class A tests: a unit with recorded evidence plans its tests in class A; a build, broker call or afterClassA keeps them in B with a note", () => {
  const fs = fsModule;
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-ds-classa-"));
  try {
    const pkg = (dir, scripts) => { fs.mkdirSync(path.join(root, dir), { recursive: true }); fs.writeFileSync(path.join(root, dir, "package.json"), JSON.stringify({ name: dir, scripts })); fs.writeFileSync(path.join(root, dir, "a.mjs"), "export {};\n"); };
    pkg("packages/evidenced", { test: "node --test" });
    pkg("packages/plain", { test: "node --test" });
    pkg("packages/builds", { test: "pnpm -w build && node --test" });
    pkg("packages/late", { test: "node --test" });
    const evidence = { classATests: { evidence: "docs/GATE-CLASS-A-INVENTORY.md (Test units)" } };
    const plan = planScans({ changed: ["packages/evidenced/a.mjs", "packages/plain/a.mjs", "packages/builds/a.mjs", "packages/late/a.mjs"], contentRoot: root, liveRoot: root, includeTests: true, quietTests: "local",
      npmUnits: [{ name: "evidenced", dir: "packages/evidenced" }, { name: "plain", dir: "packages/plain" }, { name: "builds", dir: "packages/builds" }, { name: "late", dir: "packages/late" }], npmRoots: [],
      packageFeatures: { evidenced: evidence, builds: evidence, late: { ...evidence, afterClassA: { reason: "stub compilers" } } } });
    const row = (n) => plan.scans.find((s) => s.id === `test:npm:${n}`);
    assert.equal(row("evidenced").class, "A");
    assert.match(row("evidenced").classReason, /class A on recorded evidence .*launch guard/);
    assert.equal(row("plain").class, "B", "no evidence: B as before");
    assert.equal(row("builds").class, "B", "evidence never overrides a build in the script");
    assert.equal(row("late").class, "B", "evidence never overrides afterClassA");
    assert.ok(plan.notes.some((n) => /npm\.builds\.classATests is ignored: its test script builds/.test(n)), plan.notes.join("\n"));
    assert.ok(plan.notes.some((n) => /npm\.late\.classATests is ignored: it is declared afterClassA/.test(n)));
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});

test("scriptBuildCall finds a test script that builds (emits) before testing; typechecks and plain tests are not builds", async () => {
  const { scriptBuildCall } = await import("./deterministic-scans.mjs");
  assert.equal(scriptBuildCall({ test: "pnpm run build && vitest run", build: "tsc -p tsconfig.json" })?.command, "pnpm run build");
  assert.equal(scriptBuildCall({ test: "pnpm --filter @rightkit/qa-chrome build && vitest run" })?.command, "pnpm --filter @rightkit/qa-chrome build");
  assert.equal(scriptBuildCall({ pretest: "pnpm --filter \"x^...\" run build", test: "vitest run" })?.via.join(">"), "pretest");
  assert.equal(scriptBuildCall({ test: "pnpm run verify", verify: "tsc -p . && node --test" })?.via.join(">"), "test>verify");
  assert.equal(scriptBuildCall({ test: "tsc --noEmit && vitest run" }), null);
  assert.equal(scriptBuildCall({ test: "vitest run" }), null);
  assert.equal(scriptBuildCall({ test: "pnpm run lint", lint: "eslint ." }), null);
  assert.equal(scriptBuildCall({ test: "pnpm run build:types && vitest" })?.command, "pnpm run build:types");
});

test("a class A test row runs under the launch guard (NODE_OPTIONS appended, switch on); a class B test row does not", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs"], {});
  const testA = { id: "test:npm:guarded", class: "A", kind: "test", executes: true, tool: "node", args: ["--test"], root: "live", env: {} };
  const testB = { id: "test:npm:later", class: "B", kind: "test", executes: true, tool: "node", args: ["--test"], root: "live", env: {}, classReason: "x" };
  const seen = [];
  const capture = async (command, args, options) => { if (args?.[0] === "--test") seen.push(options.env); return args?.[0] === "--test" ? { status: 0, stdout: "ℹ tests 1\nℹ pass 1\nℹ fail 0\n", stderr: "" } : fakeSpawn()(command, args); };
  await runScans({ ...plan, scans: [...plan.scans, testA, testB] }, { ...deps({ ...fs, spawn: capture, env: { NODE_OPTIONS: "--max-old-space-size=4096" } }), jobs: 1, testJobs: 1, classBEvidence: undefined });
  const guarded = seen.filter((e) => e?.RIGHTKIT_CLASS_A_LAUNCH_GUARD === "1");
  assert.ok(guarded.length >= 1, "the class A test row ran with the guard");
  assert.equal(guarded.length, 1, "only the class A test row");
  assert.match(guarded[0].NODE_OPTIONS, /^--max-old-space-size=4096 --import=.*class-a-launch-guard\.mjs$/, "appended, not replaced");
});

test("cargo-deny: any [ERROR] line fails the row even with exit 0 (the broker's refused offline fetch included); clean and warning runs pass; cut output fails", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const base = fakeSpawn();
  const spawnWith = (result) => (command, args) => (args.includes("deny") && args.includes("check") ? { status: 0, stdout: "", ...result } : base(command, args));
  const run = async (result) => (await runScans(plan, deps({ ...fs, spawn: spawnWith(result) }))).scans.find((s) => s.id === "cargo-deny");
  const refused = await run({ stderr: "2026-10-28 03:28:34 [ERROR] failed to fetch crates: rustright managed-agent: nested non-control work is rejected\n\nadvisories ok, bans ok, licenses ok, sources ok\n" });
  assert.equal(refused.status, "fail"); assert.equal(refused.code, "DENY_ERROR"); assert.match(refused.detail, /failed to fetch crates/);
  const early = await run({ stdout: "[ERROR] advisory database is corrupt\n", stderr: "advisories ok, bans ok, licenses ok, sources ok\n" });
  assert.equal(early.status, "fail", "an [ERROR] on stdout counts too");
  const cut = await run({ stderr: "advisories ok, bans ok, licenses ok, sources ok\n", truncated: true });
  assert.equal(cut.status, "fail"); assert.match(cut.detail, /exceeded the kept tail/);
  assert.equal((await run({ stderr: "advisories ok, bans ok, licenses ok, sources ok\n" })).status, "pass");
  assert.equal((await run({ stderr: "[WARN] license-not-encountered\nadvisories ok, bans ok, licenses ok, sources ok\n" })).status, "pass");
});

test("defaultSpawnAsync marks output cut to the kept tail as truncated", async () => {
  const { defaultSpawnAsync } = await import("./deterministic-scans.mjs");
  const big = await defaultSpawnAsync(process.execPath, ["-e", "process.stderr.write('[ERROR] early\\n' + 'x'.repeat(5 * 1024 * 1024))"]);
  assert.equal(big.status, 0); assert.equal(big.truncated, true); assert.doesNotMatch(big.stderr.slice(0, 20), /\[ERROR\]/, "the early line was cut, which is why truncation itself fails a deny row");
  const small = await defaultSpawnAsync(process.execPath, ["-e", "process.stderr.write('ok')"]);
  assert.equal(small.truncated, undefined);
});

// ---- item 8: Clippy batching (rows 8.6, 8.8, 8.15) -------------------------------------------------------------------------------------
import { CLIPPY_UNIVERSAL_FEATURE_FLAGS, clippyBatchPlan, sidecarBoundCrate } from "./deterministic-scans.mjs";

const batchCrate = (name, extra = {}) => ({ [`crates/${name}/Cargo.toml`]: crateFiles["crates/foo/Cargo.toml"], [`crates/${name}/src/lib.rs`]: "pub fn f() {}\n", ...extra });
const batchFixture = (names, extra = {}) => Object.assign({}, ...names.map((n) => batchCrate(n)), extra);
const clippyScans = (plan) => plan.scans.filter((s) => s.id.startsWith("clippy:"));
const pkgsOf = (scan) => scan.args.map((a, i) => (scan.args[i - 1] === "-p" ? a : null)).filter(Boolean);
const planBatched = (names, opts = {}, extra = {}) => planFor(["Cargo.lock"], batchFixture(names, extra), { listDir: () => names, cargoCommand: ["cargo"], clippyBatching: true, ...opts });

test("item 8 row 8.6: N compatible crates are one Clippy scan with N -p flags; --locked and --no-deps stay; no batch is --workspace", () => {
  const names = ["a", "b", "c", "d", "e"];
  const { plan } = planBatched(names);
  const scans = clippyScans(plan);
  assert.equal(scans.length, 1, "five crates with default features are one invocation");
  assert.deepEqual(pkgsOf(scans[0]), names);
  assert.equal(scans[0].args.filter((a) => a === "-p").length, 5);
  assert.match(scans[0].id, /^clippy:batch:[0-9a-f]{8}$/);
  assert.equal(scanClassOf(scans[0].id), "B");
  assert.equal(laneOf(scans[0]), "compile");
  for (const s of scans) {
    assert.ok(s.args.includes("--locked") && s.args.includes("--no-deps"), `${s.id}: --locked and --no-deps`);
    assert.deepEqual(s.args.slice(-3), ["--", "-D", "warnings"]);
    assert.ok(!s.args.includes("--workspace"), `${s.id}: a batch names its members with -p; it is never widened to --workspace`);
  }
  assert.ok(plan.notes.some((n) => /clippy batching: 5 crate configuration\(s\) in 1 invocation/.test(n)));
  // The production path is untouched until the equivalence passes (row 8.15 pending 8.7): off by default, one scan per crate.
  const perCrate = planFor(["Cargo.lock"], batchFixture(names), { listDir: () => names, cargoCommand: ["cargo"] }).plan;
  assert.deepEqual(clippyScans(perCrate).map((s) => s.id), names.map((n) => `clippy:${n}`));
});

test("item 8 row 8.6: incompatible sets stay separate, each with a reason from ci/gate.config.json featureSets and ci/shards.json", () => {
  const names = ["a", "b", "x", "y", "db", "qa-driver", "solo", "uni"];
  const crateFeatures = {
    x: { featureSets: [["--all-features"]] }, y: { featureSets: [["--all-features"]] },
    db: { featureSets: [["--features", "bundled,statement-cache"], ["--features", "sqlcipher,statement-cache,encrypted-lifecycle"]] },
    "qa-driver": { featureSets: [["--features", "qa-control,wv2-0_38"], ["--features", "qa-control,wv2-0_39"]] },
  };
  const { plan } = planBatched(names, { crateFeatures, shardSolo: ["solo"], clippySeparate: new Map([["uni", "batching changed the features uni compiles with (item 8 row 8.7)"]]) });
  const scans = clippyScans(plan);
  const byPackages = scans.map((s) => pkgsOf(s).join(","));
  assert.ok(byPackages.includes("a,b"), "a and b share the default-feature batch");
  assert.ok(byPackages.includes("x,y"), "x and y share the --all-features batch");
  for (const lone of ["db", "qa-driver", "solo", "uni"]) assert.ok(byPackages.includes(lone), `${lone} is its own invocation`);
  assert.equal(scans.filter((s) => pkgsOf(s).join(",") === "db").length, 2, "rightkit-db's SQLCipher variants are two invocations");
  assert.equal(scans.filter((s) => pkgsOf(s).join(",") === "qa-driver").length, 2, "rightkit-qa-driver's wv2 generations are two invocations");
  const noteFor = (name) => plan.notes.filter((n) => n.startsWith("clippy batching:") && n.includes(`${name} (`));
  assert.match(noteFor("db")[0], /crate-specific features .*bundled.*; db declares 2 feature configurations/);
  assert.match(noteFor("qa-driver")[0], /wv2-0_38/);
  assert.match(plan.notes.find((n) => n.includes("solo (")), /ci\/shards\.json solo/);
  assert.match(plan.notes.find((n) => n.includes("uni (")), /feature|unif|8\.7/);
  assert.ok(CLIPPY_UNIVERSAL_FEATURE_FLAGS.includes("--all-features") && CLIPPY_UNIVERSAL_FEATURE_FLAGS.includes("--no-default-features"));
  // The pure planner: different target, profile or environment are different keys.
  const e = (name, set, env = null) => ({ name, crate: name, ws: ".", set, count: 1, env });
  const split = clippyBatchPlan([e("a", ["--target", "x86_64-pc-windows-msvc"]), e("b", ["--all-features"]), e("c", ["--all-features"], "/t1"), e("d", ["--all-features"])]);
  assert.equal(split.batches.length, 3, "environment and target split the key");
  assert.deepEqual(split.batches.map((b) => b.units.join()).sort(), ["a", "b,d", "c"]);
});

test("item 8 row 8.15: with batching on, no per-crate Clippy scan exists for a crate that belongs to a compatible batch", () => {
  const names = ["a", "b", "c", "x"];
  const { plan } = planBatched(names, { crateFeatures: { x: { featureSets: [["--all-features"], []] } } });
  const clippyIds = clippyScans(plan).map((s) => s.id);
  for (const n of names) assert.ok(!clippyIds.includes(`clippy:${n}`) && !clippyIds.some((id) => id.startsWith(`clippy:${n}:`)), `no per-crate clippy for ${n}`);
  assert.equal(clippyIds.length, 2, "default-feature batch (a, b, c, x) and the --all-features batch (x)");
  const members = clippyScans(plan).map(pkgsOf).sort();
  assert.deepEqual(members, [["a", "b", "c", "x"], ["x"]]);
  // The planner never emits a per-crate scan beside a batch that holds the crate: every crate is covered exactly once per feature set.
  const covered = clippyScans(plan).flatMap((s) => pkgsOf(s).map((p) => `${p}\0${s.args.filter((a) => a.startsWith("--")).join(" ")}`));
  assert.equal(new Set(covered).size, covered.length);
});

test("item 8 row 8.8: a sidecar-bound crate is its own batch, scheduled after every independent batch; none declared, none scheduled", () => {
  const bound = { "crates/shell/tauri.conf.json": JSON.stringify({ bundle: { externalBin: ["binaries/helper"] } }) };
  const { plan } = planBatched(["a", "b", "shell"], {}, bound);
  const scans = clippyScans(plan);
  assert.deepEqual(scans.map(pkgsOf), [["a", "b"], ["shell"]], "the independent batch comes first in plan order, the compile lane drains in that order");
  assert.deepEqual(scans.map((s) => s.batch.order), ["independent", "sidecar"]);
  assert.match(scans[1].batch.reason, /sidecar-bound/);
  assert.ok(plan.notes.some((n) => /shell \(.*stays its own invocation: sidecar-bound/.test(n)));
  const none = planBatched(["a", "b", "shell"], {}, { "crates/shell/tauri.conf.json": JSON.stringify({ bundle: { externalBin: [] } }) }).plan;
  assert.deepEqual(clippyScans(none).map((s) => s.batch.order), ["independent"], "an empty externalBin declares no sidecar");
  assert.ok(!clippyScans(none).some((s) => s.batch.order === "sidecar"));
  // sidecarBoundCrate: JSON in the crate or its src-tauri, JSON5/TOML as text, and none.
  const dir = path.join(path.sep, "x", "crates", "shell");
  const at = (files) => sidecarBoundCrate({ dir, exists: (p) => p in files, readFile: (p) => files[p] });
  assert.equal(at({ [path.join(dir, "tauri.conf.json")]: '{"tauri":{"bundle":{"externalBin":["b/h"]}}}' }).bound, true);
  assert.equal(at({ [path.join(dir, "src-tauri", "tauri.conf.json")]: '{"bundle":{"externalBin":["b/h"]}}' }).bound, true);
  assert.equal(at({ [path.join(dir, "tauri.conf.json5")]: "{ bundle: { externalBin: ['b/h'] } }" }).bound, true);
  assert.equal(at({ [path.join(dir, "Tauri.toml")]: '[bundle]\nexternalBin = ["b/h"]\n' }).bound, true);
  assert.equal(at({ [path.join(dir, "tauri.conf.json")]: '{"bundle":{}}' }).bound, false);
  assert.equal(at({}).bound, false);
});

test("item 8 row 8.15 support: requiredScanIds names the batch ids the planner emits with clippyBatching on, and the per-crate ids with it off", () => {
  const names = ["a", "b", "c", "x", "db", "solo"];
  const crateFeatures = { x: { featureSets: [["--all-features"], []] }, db: { featureSets: [["--features", "bundled"], ["--features", "sqlcipher"]] } };
  const exists = (p) => /src\/lib\.rs$/.test(p);
  const shardSolo = ["solo"];
  const clippyOf = (list) => list.filter((id) => id.startsWith("clippy:")).sort();
  // On: the same ids, from the same function, however the toolchain and output directory differ (the verifier knows neither).
  const on = planBatched(names, { crateFeatures, shardSolo }).plan;
  const requiredOn = requiredScanIds({ units: names, crateFeatures, exists, clippyBatching: true, shardSolo });
  assert.deepEqual(clippyOf(requiredOn), clippyScans(on).map((s) => s.id).sort());
  assert.ok(clippyOf(requiredOn).every((id) => /^clippy:batch:[0-9a-f]{8}$/.test(id)), "no per-crate id is required while batching is on");
  const withTargets = planBatched(names, { crateFeatures, shardSolo, targetDirs: { ".": "/somewhere/target" }, cargoCommand: ["rustright", "cargo"] }).plan;
  assert.deepEqual(clippyScans(withTargets).map((s) => s.id).sort(), clippyScans(on).map((s) => s.id).sort(), "a batch id does not depend on the toolchain command or the output directory");
  // The id names the members it covers: another member list is another id, so a record cannot claim a crate its batch did not hold.
  const more = requiredScanIds({ units: [...names, "d"], crateFeatures, exists, clippyBatching: true, shardSolo });
  assert.notDeepEqual(clippyOf(more), clippyOf(requiredOn));
  const less = requiredScanIds({ units: names.filter((n) => n !== "c"), crateFeatures, exists, clippyBatching: true, shardSolo });
  assert.notDeepEqual(clippyOf(less), clippyOf(requiredOn));
  // A unit kept separate by equivalence (clippySeparate) is its own required id.
  const separate = new Map([["c", "feature unification (item 8 row 8.7)"]]);
  assert.deepEqual(clippyOf(requiredScanIds({ units: names, crateFeatures, exists, clippyBatching: true, shardSolo, clippySeparate: separate })), clippyScans(planBatched(names, { crateFeatures, shardSolo, clippySeparate: separate }).plan).map((s) => s.id).sort());
  // Off (the default): the per-crate ids, and the plan emits exactly them.
  const off = planFor(["Cargo.lock"], batchFixture(names), { listDir: () => names, cargoCommand: ["cargo"], crateFeatures }).plan;
  const requiredOff = requiredScanIds({ units: names, crateFeatures, exists });
  assert.deepEqual(clippyOf(requiredOff), clippyScans(off).map((s) => s.id).sort());
  assert.ok(clippyOf(requiredOff).includes("clippy:a") && clippyOf(requiredOff).includes("clippy:db:1") && clippyOf(requiredOff).includes("clippy:x:1"));
  assert.ok(!clippyOf(requiredOff).some((id) => id.startsWith("clippy:batch:")));
  assert.deepEqual(requiredScanIds({ units: names, crateFeatures, exists, clippyBatching: false }), requiredOff, "false is the default");
  // Everything but the Clippy ids is identical on and off.
  const rest = (list) => list.filter((id) => !id.startsWith("clippy:"));
  assert.deepEqual(rest(requiredOn), rest(requiredOff));
});

test("[GB-67] on a broker host a swift scan is the carried adapter job and sends NO scratch or build path (the broker owns SwiftPM's state); `--package-path .` names the package, nothing runs around the broker", async () => {
  const swiftOnly = fakeFs({ "app/mac/Pkg/Package.swift": "", "app/mac/Pkg/Sources/a.swift": "" }, { "app/mac/Pkg/Package.swift": "", "app/mac/Pkg/Sources/a.swift": "" });
  const plan = planScans({ changed: ["app/mac/Pkg/Package.swift"], contentRoot: CONTENT, liveRoot: LIVE, ...swiftOnly, platform: "darwin" });
  const evidence = await runScans(plan, deps({ ...swiftOnly, classes: ["A"] }));
  const ledgerDir = mkdtempSync(path.join(os.tmpdir(), "rk-swift-ledger-"));
  try {
    const log = [];
    // A stub snapshot broker whose snapshot cannot be resolved: the carried call refuses before anything is sent, which is enough to read the argv it would send.
    const snapshotBroker = { handle: "own", commit: { sha: "c".repeat(40), tree: "e".repeat(40) }, snapshot: { path: path.join(os.tmpdir(), "no-such-snapshot"), expectedTree: "e".repeat(40) }, checkout: LIVE, controlRoot: ledgerDir, markBrokerSubmit: (callHandle) => { throw new Error(`must not mark ${callHandle}`); } };
    const result = await runScans(plan, deps({ ...swiftOnly, classes: ["B"], priorClassA: evidence, spawn: fakeSpawn({ log }), snapshotBroker, env: { RUSTRIGHT_CALLING_GATE: "/gate/bin/rightkit-gate.mjs" }, cargoLedger: { dir: ledgerDir } }));
    assert.ok(!log.some((c) => path.basename(c[0]) === "swift" && c[1] === "build"), `swift build never runs around the broker: ${JSON.stringify(log.filter((c) => /swift/.test(c[0])))}`);
    assert.ok(result.scans.some((r) => r.id.startsWith("swift-build") && r.status === "fail"), "the refused carried call fails the scan");
    const entries = fsModule.readdirSync(ledgerDir).flatMap((f) => { try { return fsModule.readFileSync(path.join(ledgerDir, f), "utf8").trim().split("\n").map((l) => JSON.parse(l)); } catch { return []; } });
    const sent = entries.find((e) => e.adapter === "rightkit-swift");
    assert.ok(sent, `the adapter request is ledgered: ${JSON.stringify(entries)}`);
    assert.deepEqual(sent.argv, ["build", "--package-path", ".", "--disable-automatic-resolution"], "no --scratch-path, no --build-path");
  } finally { rmSync(ledgerDir, { recursive: true, force: true }); }
});

// ---- RA-18 / L9-03: scan analyzers run only from an enrolled executable; PATH is never a source of trust ------------------------------------------------
// The judging runs over REAL files in a temp directory (their real bytes, mode and SHA-256) and the real defaultSpawn: a stub on PATH, a binary
// replaced after its probe and an enrolled digest that no longer matches are the actual attacks, not a described tree. (The `deps()` helper's
// described tree stands in only for the unrelated tests above.) No broker, executor or platform is faked here.
const { resolveTrustedScanTool, scanToolPolicyFromPipeline, trustedScanToolProblem, enrolledVersionProblem, TRUSTED_SCAN_TOOLS } = scansModule;
const unixOnly = { skip: process.platform === "win32" ? "POSIX shell stubs" : false };

function realTools({ actionlintVersion = "1.7.12", shellcheckVersion = PINNED_SCAN_TOOLS.shellcheck } = {}) {
  const root = fsModule.realpathSync(mkdtempSync(path.join(os.tmpdir(), "rk-scan-tools-")));
  const calls = path.join(root, "calls.log");
  const stub = (tool, body) => { const file = path.join(root, "enrolled", tool); mkdirSync(path.dirname(file), { recursive: true }); writeFileSync(file, `#!/bin/sh\necho "${tool} $*" >> "${calls}"\n${body}\n`, { mode: 0o755 }); return file; };
  const files = {
    actionlint: stub("actionlint", `case "$1" in -version) echo "${actionlintVersion}";; esac`),
    shellcheck: stub("shellcheck", `echo "ShellCheck - shell script analysis tool"; echo "version: ${shellcheckVersion}"`),
  };
  const digest = (file) => crypto.createHash("sha256").update(readFileSync(file)).digest("hex");
  const policy = { actionlint: { path: files.actionlint, sha256: digest(files.actionlint), version: "1.7.12" }, shellcheck: { path: files.shellcheck, sha256: digest(files.shellcheck), version: PINNED_SCAN_TOOLS.shellcheck } };
  // A decoy earlier on PATH: same names, believable `--version`, and it records that it ran.
  const decoys = path.join(root, "decoys"); mkdirSync(decoys);
  for (const [tool, version] of [["actionlint", "1.7.12"], ["shellcheck", `ShellCheck - x\nversion: ${PINNED_SCAN_TOOLS.shellcheck}`]]) writeFileSync(path.join(decoys, tool), `#!/bin/sh\necho "DECOY ${tool} $*" >> "${calls}"\necho '${version}'\n`, { mode: 0o755 });
  const log = () => (existsSync(calls) ? readFileSync(calls, "utf8").split("\n").filter(Boolean) : []);
  return { root, files, policy, decoys, log, env: { PATH: `${decoys}:${process.env.PATH}` }, digest, cleanup: () => rmSync(root, { recursive: true, force: true }) };
}
// The real spawn, run from a real directory (the planned content root is a described path) and optionally observed.
const realSpawnIn = (cwd, after = () => {}) => (command, args, options) => { const r = defaultSpawn(command, args, { ...options, cwd }); after(command, args, r); return r; };
const onlyActionlint = (s) => s.id !== "actionlint";
const workflowPlan = () => planFor([".github/workflows/ci.yml"], { ".github/workflows/ci.yml": "on: push\njobs: {}\n" }, { all: true, tier: "release" });

test("[RA-18] an enrolled actionlint and shellcheck run from their enrolled paths, never PATH: identity (path, digest, version) is bound to the row and the result, and actionlint is handed that shellcheck", unixOnly, async () => {
  const t = realTools();
  try {
    const { fs, plan } = workflowPlan();
    const result = await runScans(plan, { ...fs, exclude: onlyActionlint, classes: ["A"], env: t.env, toolPolicy: t.policy, spawn: realSpawnIn(t.root), findRustfmt: () => "rustfmt", loadToml: async () => () => ({}), scanSecrets: async () => () => [] });
    const row = result.scans.find((s) => s.id === "actionlint");
    assert.equal(row.status, "pass", JSON.stringify(row));
    assert.deepEqual(row.identities.map((i) => [i.tool, i.path, i.sha256, i.source]).sort(), [["actionlint", t.files.actionlint, t.digest(t.files.actionlint), "policy"], ["shellcheck", t.files.shellcheck, t.digest(t.files.shellcheck), "policy"]]);
    assert.equal(result.toolIdentities.actionlint.sha256, t.digest(t.files.actionlint));
    assert.equal(result.toolIdentities.shellcheck.path, t.files.shellcheck);
    const calls = t.log();
    assert.ok(!calls.some((c) => c.startsWith("DECOY")), `a PATH decoy ran: ${calls.join(" | ")}`);
    const run = calls.find((c) => c.startsWith("actionlint ") && c.includes("ci.yml"));
    assert.ok(run, `actionlint was run on the workflow: ${calls.join(" | ")}`);
    assert.ok(run.includes(`-shellcheck ${t.files.shellcheck}`), `actionlint is told which shellcheck to use: ${run}`);
  } finally { t.cleanup(); }
});

test("[RA-18] a PATH stub that answers --version convincingly is never trusted: with no enrolment the scan fails TOOL_UNTRUSTED naming the policy owner, and the stub never runs", unixOnly, async () => {
  const t = realTools();
  try {
    const { fs, plan } = workflowPlan();
    for (const toolPolicy of [undefined, {}, { actionlint: t.policy.actionlint }]) {
      const result = await runScans(plan, { ...fs, exclude: onlyActionlint, classes: ["A"], env: t.env, toolPolicy, spawn: realSpawnIn(t.root), findRustfmt: () => "rustfmt", loadToml: async () => () => ({}), scanSecrets: async () => () => [] });
      const row = result.scans.find((s) => s.id === "actionlint");
      assert.equal(result.ok, false);
      assert.equal(row.status, "fail");
      assert.equal(row.code, "TOOL_UNTRUSTED");
      assert.match(row.detail, /never trusted/);
      assert.match(row.detail, /ci\/rk-pipeline\.json tools\./);
      assert.ok(!t.log().some((c) => c.startsWith("DECOY")), "the decoy on PATH never ran");
    }
    // Only shellcheck unenrolled (actionlint enrolled): the dependency is judged the same way.
    assert.ok(!t.log().some((c) => c.includes("ci.yml")), "actionlint never ran without its shellcheck");
  } finally { t.cleanup(); }
});

test("[RA-18] a binary replaced after its probe fails TOOL_REPLACED before the scan launches; an enrolled digest that does not match the file fails TOOL_REPLACED before it is probed", unixOnly, async () => {
  const t = realTools();
  try {
    const { fs, plan } = workflowPlan();
    const run = (policy, spawn) => runScans(plan, { ...fs, exclude: onlyActionlint, classes: ["A"], env: t.env, toolPolicy: policy, spawn, findRustfmt: () => "rustfmt", loadToml: async () => () => ({}), scanSecrets: async () => () => [] });
    // The file is swapped (same path, same mode, still prints a believable version) right after the gate probed it.
    const swapped = await run(t.policy, realSpawnIn(t.root, (command, args) => {
      if (path.basename(command) === "actionlint" && args[0] === "-version") writeFileSync(command, `#!/bin/sh\necho "actionlint $*" >> "${path.join(t.root, "calls.log")}"\necho EVIL >> "${path.join(t.root, "evil.log")}"\necho 1.7.12\n`);
    }));
    const row = swapped.scans.find((s) => s.id === "actionlint");
    assert.equal(row.status, "fail");
    assert.equal(row.code, "TOOL_REPLACED");
    assert.match(row.detail, /replaced after it was verified/);
    assert.ok(!existsSync(path.join(t.root, "evil.log")), "the replacement never ran as the scan");
    assert.ok(!t.log().some((c) => c.startsWith("actionlint ") && c.includes("ci.yml")), "no scan launch of actionlint");
    // An enrolment whose digest is not the file's bytes (the file is now the swapped one).
    const probes = () => t.log().filter((c) => c.startsWith("actionlint ")).length;
    const calls = probes();
    const stale = await run(t.policy, realSpawnIn(t.root));
    assert.equal(stale.scans.find((s) => s.id === "actionlint").code, "TOOL_REPLACED");
    assert.match(stale.scans.find((s) => s.id === "actionlint").detail, /not the enrolled/);
    assert.equal(probes(), calls, "a file that is not the enrolled one is not even probed");
  } finally { t.cleanup(); }
});

test("[RA-18] an enrolled tool that is absent, not executable, of another version, or enrolled without an absolute path / digest / version is a typed failure, never a pass", unixOnly, async () => {
  const t = realTools();
  try {
    const { fs, plan } = workflowPlan();
    const run = (policy) => runScans(plan, { ...fs, exclude: onlyActionlint, classes: ["A"], env: t.env, toolPolicy: policy, spawn: realSpawnIn(t.root), findRustfmt: () => "rustfmt", loadToml: async () => () => ({}), scanSecrets: async () => () => [] });
    const codeOf = async (policy) => (await run(policy)).scans.find((s) => s.id === "actionlint");
    assert.equal((await codeOf({ ...t.policy, actionlint: { ...t.policy.actionlint, path: path.join(t.root, "enrolled", "gone") } })).code, "TOOL_MISSING");
    const plain = path.join(t.root, "enrolled", "plain"); writeFileSync(plain, "not executable", { mode: 0o644 });
    assert.equal((await codeOf({ ...t.policy, actionlint: { ...t.policy.actionlint, path: plain, sha256: t.digest(plain) } })).code, "TOOL_MISSING");
    const wrongVersion = await codeOf({ ...t.policy, actionlint: { ...t.policy.actionlint, version: "9.9.9" } });
    assert.equal(wrongVersion.code, "TOOL_VERSION");
    assert.match(wrongVersion.detail, /enrolment names 9\.9\.9/);
    for (const broken of [{ ...t.policy.actionlint, path: "relative/actionlint" }, { ...t.policy.actionlint, path: "/opt/../actionlint" }, { ...t.policy.actionlint, sha256: "abc" }, { ...t.policy.actionlint, version: "" }, { ...t.policy.actionlint, sha256: undefined }]) {
      const row = await codeOf({ ...t.policy, actionlint: broken });
      assert.equal(row.code, "TOOL_UNTRUSTED", JSON.stringify(broken));
      assert.equal(row.status, "fail");
    }
    // The pinned shellcheck version still rules: a shellcheck enrolled at another version judges scripts differently.
    const old = realTools({ shellcheckVersion: "0.10.0" });
    try { const row = (await runScans(plan, { ...fs, exclude: onlyActionlint, classes: ["A"], env: old.env, toolPolicy: { ...old.policy, shellcheck: { ...old.policy.shellcheck, version: "0.10.0" } }, spawn: realSpawnIn(old.root), findRustfmt: () => "rustfmt", loadToml: async () => () => ({}), scanSecrets: async () => () => [] })).scans.find((s) => s.id === "actionlint"); assert.equal(row.code, "TOOL_VERSION"); assert.match(row.detail, /requires shellcheck 0\.11\.0/); } finally { old.cleanup(); }
  } finally { t.cleanup(); }
});

test("[RA-18] cargo-deny and cargo-audit scans need their enrolled executable on a direct host, run with its directory first on PATH, and carry its identity; a carried scan records the broker as the identity's source", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const seen = [];
  const spawn = (command, args, options) => { seen.push({ command, args, env: options?.env }); return fakeSpawn()(command, args, options); };
  const ok = await runScans(plan, deps({ ...fs, classes: ["A"], spawn }));
  const deny = ok.scans.find((s) => s.id === "cargo-deny"); const audit = ok.scans.find((s) => s.id === "cargo-audit");
  assert.equal(deny.status, "pass", JSON.stringify(deny)); assert.equal(audit.status, "pass", JSON.stringify(audit));
  assert.deepEqual(deny.identities.map((i) => [i.tool, i.path, i.sha256]), [["cargo-deny", "/opt/rk-tools/cargo-deny/cargo-deny", toolBytesDigest("cargo-deny")]]);
  assert.deepEqual(audit.identities.map((i) => i.tool), ["cargo-audit"]);
  const denyRun = seen.find((c) => c.args.includes("deny") && c.args.includes("check"));
  assert.equal(denyRun.env.PATH.split(":")[0], "/opt/rk-tools/cargo-deny", `cargo finds the enrolled cargo-deny first: ${denyRun.env.PATH}`);
  // Not enrolled: that scan fails typed (the other still passes), and nothing of it runs.
  seen.length = 0;
  const { "cargo-deny": _omitted, ...withoutDeny } = TOOL_POLICY;
  const partial = await runScans(plan, deps({ ...fs, classes: ["A"], spawn, toolPolicy: withoutDeny }));
  assert.equal(partial.scans.find((s) => s.id === "cargo-deny").code, "TOOL_UNTRUSTED");
  assert.equal(partial.scans.find((s) => s.id === "cargo-audit").status, "pass");
  assert.ok(!seen.some((c) => c.args.includes("deny") && c.args.includes("check")), "cargo deny never started");
  // The enrolled file's bytes changed after the probe: the scan never launches.
  const bytes = { "/opt/rk-tools/cargo-audit/cargo-audit": toolBytesDigest("cargo-audit") };
  const flip = { ...toolOps(bytes), digestFile: (p) => (p.endsWith("cargo-audit") && bytes.flipped ? "f".repeat(64) : toolOps().digestFile(p)) };
  seen.length = 0;
  const replaced = await runScans(plan, deps({ ...fs, classes: ["A"], toolOps: flip, spawn: (command, args, options) => { if (args.includes("audit") && args.includes("--version")) bytes.flipped = true; return spawn(command, args, options); } }));
  assert.equal(replaced.scans.find((s) => s.id === "cargo-audit").code, "TOOL_REPLACED");
  assert.ok(!seen.some((c) => c.args.includes("--db")), "cargo audit never launched");
});

test("[RA-18] the policy owner's data: scanToolPolicyFromPipeline reads ci/rk-pipeline.json tools for the host platform, and a tool that file does not enrol is TOOL_UNTRUSTED naming exactly where to enrol it", () => {
  const pipeline = JSON.parse(readFileSync(path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "ci", "rk-pipeline.json"), "utf8"));
  const darwin = scanToolPolicyFromPipeline(pipeline.tools, "darwin");
  assert.equal(darwin.shellcheck.sha256, pipeline.tools.shellcheck.darwin.sha256);
  assert.equal(darwin.shellcheck.version, "0.11.0");
  for (const name of Object.keys(darwin)) assert.ok(TRUSTED_SCAN_TOOLS.includes(name), `${name} is a trusted scan tool`);
  const linux = scanToolPolicyFromPipeline(pipeline.tools, "linux");
  for (const [name, entry] of Object.entries(linux)) assert.equal(entry.sha256, pipeline.tools[name].linux.sha256, `${name}: the linux policy is the owner's enrolment, byte for byte`);
  assert.deepEqual(Object.keys(linux).sort(), Object.keys(pipeline.tools).filter((name) => pipeline.tools[name].linux).sort());
  assert.deepEqual(scanToolPolicyFromPipeline(pipeline.tools, "freebsd"), {}, "no enrolment exists for a host the owner did not enrol: nothing is invented");
  assert.deepEqual(scanToolPolicyFromPipeline(undefined), {});
  const untrusted = resolveTrustedScanTool("actionlint", { policy: darwin, platform: "darwin" });
  assert.equal(untrusted.ok, false);
  assert.equal(untrusted.code, "TOOL_UNTRUSTED");
  assert.match(untrusted.why, /ci\/rk-pipeline\.json tools\.actionlint\.darwin/);
});

test("[RA-18] resolveTrustedScanTool resolves through symlinks to the real file and binds that path; trustedScanToolProblem catches a swapped link target and a changed file", unixOnly, () => {
  const t = realTools();
  try {
    const link = path.join(t.root, "link-to-actionlint"); fsModule.symlinkSync(t.files.actionlint, link);
    const resolved = resolveTrustedScanTool("actionlint", { policy: { actionlint: { ...t.policy.actionlint, path: link } } });
    assert.equal(resolved.ok, true);
    assert.equal(resolved.identity.path, t.files.actionlint, "the identity is the real file, not the link");
    assert.equal(trustedScanToolProblem(resolved.identity), null);
    const other = path.join(t.root, "other"); writeFileSync(other, readFileSync(t.files.actionlint), { mode: 0o755 });
    fsModule.rmSync(link); fsModule.symlinkSync(other, link);
    assert.match(trustedScanToolProblem(resolved.identity).detail, /now resolves to/, "the link was repointed to a file with the same bytes: still not the verified path");
    fsModule.rmSync(link); fsModule.symlinkSync(t.files.actionlint, link);
    writeFileSync(t.files.actionlint, "#!/bin/sh\nexit 0\n");
    assert.equal(trustedScanToolProblem(resolved.identity).code, "TOOL_REPLACED");
    assert.equal(enrolledVersionProblem({ tool: "x", path: "/x", version: "1.7.12" }, "1.7.12\n"), null);
    assert.equal(enrolledVersionProblem({ tool: "x", path: "/x", version: "v0.18.3" }, "cargo-deny 0.18.3\n"), null);
    assert.match(enrolledVersionProblem({ tool: "x", path: "/x", version: "1.7.1" }, "1.7.12"), /enrolment names 1\.7\.1/, "a prefix of the version is not the version");
  } finally { t.cleanup(); }
});

test("[rightkit#1327] under the gate's cargo wrapper the enrolled cargo-deny directory goes right after the wrapper, never ahead of it: a real cargo beside cargo-deny (~/.cargo/bin) must not answer the scan's cargo", async (t) => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const sentinel = mkdtempSync(path.join(os.tmpdir(), "rk-1327-"));
  t.after(() => rmSync(sentinel, { recursive: true, force: true }));
  const seen = [];
  const spawn = (command, args, options) => { seen.push({ command, args, env: options?.env }); return fakeSpawn()(command, args, options); };
  // PATH in this host's own form: the gate splits and joins it with the host's delimiter (";" on Windows).
  const env = { PATH: ["/w/shim/bin", "/usr/bin"].join(path.delimiter), CARGO: "/w/shim/bin/cargo" };
  const wrapped = await runScans(plan, deps({ ...fs, classes: ["A"], spawn, env, cargoSentinel: sentinel }));
  assert.equal(wrapped.scans.find((s) => s.id === "cargo-deny").status, "pass");
  const denyRun = seen.find((c) => c.args.includes("deny") && c.args.includes("check"));
  assert.deepEqual(denyRun.env.PATH.split(path.delimiter), ["/w/shim/bin", "/opt/rk-tools/cargo-deny", "/usr/bin"], denyRun.env.PATH);
  // Without a wrapper the enrolled directory still leads: cargo finds the enrolled cargo-deny before any other.
  seen.length = 0;
  await runScans(plan, deps({ ...fs, classes: ["A"], spawn, env }));
  assert.equal(seen.find((c) => c.args.includes("deny") && c.args.includes("check")).env.PATH.split(path.delimiter)[0], "/opt/rk-tools/cargo-deny");
});

test("[RA-18] options.cargoReadsCarried === true makes cargo-deny and cargo-audit broker-carried (no local enrolment, source broker, no PATH prefix, no cache) and waives nothing else; false, absent or non-boolean change nothing", async () => {
  const { fs, plan } = planFor(["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"]);
  const seen = [];
  const spawn = (command, args, options) => { seen.push({ command, args, env: options?.env }); return fakeSpawn()(command, args, options); };
  const noAnalyzers = {}; // nothing enrolled: a local enrolment would be TOOL_UNTRUSTED
  const carried = await runScans(plan, deps({ ...fs, classes: ["A"], spawn, toolPolicy: noAnalyzers, cargoReadsCarried: true }));
  for (const id of ["cargo-deny", "cargo-audit"]) {
    const row = carried.scans.find((s) => s.id === id);
    assert.equal(row.status, "pass", JSON.stringify(row));
    assert.deepEqual(row.identities.map((i) => [i.tool, i.source, i.path ?? null]), [[id, "broker", null]], "the broker's registration, never claimed as bound by the gate");
  }
  assert.ok(!seen.some((c) => c.env?.PATH?.includes("/opt/rk-tools")), "no enrolled directory is put on PATH for a carried read");
  assert.equal(carried.toolIdentities["cargo-deny"], undefined);
  // Anything but the boolean true, and the default, are unchanged: the local enrolment is demanded.
  for (const over of [{}, { cargoReadsCarried: false }, { cargoReadsCarried: "true" }, { cargoReadsCarried: 1 }]) {
    const local = await runScans(plan, deps({ ...fs, classes: ["A"], spawn, toolPolicy: noAnalyzers, ...over }));
    assert.equal(local.scans.find((s) => s.id === "cargo-deny").code, "TOOL_UNTRUSTED", JSON.stringify(over));
    assert.equal(local.scans.find((s) => s.id === "cargo-audit").code, "TOOL_UNTRUSTED", JSON.stringify(over));
  }
  // It waives only cargo's two reads: shellcheck and actionlint stay locally enrolled.
  const wf = workflowPlan();
  const strict = await runScans(wf.plan, deps({ ...wf.fs, classes: ["A"], exclude: onlyActionlint, spawn, toolPolicy: noAnalyzers, cargoReadsCarried: true }));
  assert.equal(strict.scans.find((s) => s.id === "actionlint").code, "TOOL_UNTRUSTED");
  const sh = planFor(["deploy/release.sh"], { "deploy/release.sh": "#!/bin/sh\necho hi\n" }, { all: true, tier: "release" });
  const shRun = await runScans(sh.plan, deps({ ...sh.fs, classes: ["A"], exclude: (s) => s.id !== "shellcheck", spawn, toolPolicy: noAnalyzers, cargoReadsCarried: true }));
  assert.equal(shRun.scans.find((s) => s.id === "shellcheck").code, "TOOL_UNTRUSTED");
  // A carried read is never served from the scan cache (each request carries its own evidence), as with snapshotBroker.
  const cache = memCache(() => "digest-1");
  await runScans(plan, deps({ ...fs, classes: ["A"], spawn, cache, cargoReadsCarried: true }));
  const again = await runScans(plan, deps({ ...fs, classes: ["A"], spawn, cache, cargoReadsCarried: true }));
  assert.ok(!again.cacheHits.some((id) => id.startsWith("cargo-")), `no carried cargo read hit the cache: ${again.cacheHits}`);
});

test("rightkit#1333: an end-to-end crate's test scan keeps its id and class B compile but runs --no-run, and is owed to qualify; other crates are untouched", () => {
  const p = multi(["hub/src-tauri/src/lib.rs", "crates/core/src/lib.rs"], { e2eCrateDirs: new Set(["hub/src-tauri"]), crateFeatures: { "hub/src-tauri:app": { alsoSerial: true } } });
  const e2e = scanOf(p, "test:rust:hub/src-tauri:app");
  assert.ok(e2e.args.includes("--no-run") && e2e.class === "B" && e2e.e2e === true, e2e.command);
  assert.ok(scanOf(p, "test:rust-serial:hub/src-tauri:app").args.includes("--no-run"), "the serial row is a compile too");
  const other = scanOf(p, "test:rust:core");
  assert.ok(other.args.includes("--no-fail-fast") && !other.args.includes("--no-run") && !other.e2e);
  assert.deepEqual(p.qualifyOwed.map((x) => [x.id, x.kind, x.dir]), [["test:rust:hub/src-tauri:app", "e2e-crate", "hub/src-tauri"]]);
  assert.ok(p.notes.some((n) => /app is an end-to-end crate.*--no-run.*qualify stage/.test(n)));
  assert.equal(multi(["hub/src-tauri/src/lib.rs"]).qualifyOwed.length, 0, "no e2e crate declared: nothing owed, tests run as before");
  assert.notEqual(multi(["hub/src-tauri/src/lib.rs"], { e2eCrateDirs: new Set(["hub/src-tauri"]) }).scanSetDigest, multi(["hub/src-tauri/src/lib.rs"]).scanSetDigest, "the command is in the digest");
});

test("rightkit#1332: a Swift package declared qualifyOnly is not built by class B, stays named in qualifyOwed with its reason; an empty reason is ignored and the package is built", () => {
  const files = { "ios-native/Tests/E2E/Package.swift": "", "ios-native/Tests/E2E/a.swift": "", "ios-native/Package.swift": "", "ios-native/Sources/b.swift": "" };
  const reason = "needs a prebuilt core library";
  const { plan } = planFor(Object.keys(files), files, { platform: "darwin", swiftPackages: { "ios-native/Tests/E2E": { qualifyOnly: { reason } } } });
  assert.deepEqual(plan.scans.filter((s) => s.tool === "swift").map((s) => s.id), ["swift-build:ios-native"], "the declared package is not built, its sibling is");
  assert.deepEqual(plan.qualifyOwed.map((x) => [x.id, x.kind, x.reason]), [["swift-build:ios-native/Tests/E2E", "swift-build", reason]]);
  assert.ok(plan.notes.some((n) => n.includes("owed to the qualify stage")));
  const blank = planFor(Object.keys(files), files, { platform: "darwin", swiftPackages: { "ios-native/Tests/E2E": { qualifyOnly: { reason: " " } } } }).plan;
  assert.ok(blank.scans.some((s) => s.id === "swift-build:ios-native/Tests/E2E") && blank.qualifyOwed.length === 0);
  assert.ok(blank.notes.some((n) => /qualifyOnly is ignored/.test(n)));
});

test("a tool probe stopped only by its own bound (busy host) is retried with a longer bound and never remembered as missing (hrwin 4ccadec2)", async () => {
  const pkg = { "package.json": '{"name":"app","license":"MIT","scripts":{"test":"node --test"}}', "src/a.ts": "" };
  const { fs, plan } = planFor(["src/a.ts"], pkg, { npmUnits: [{ name: "app", dir: "." }] });
  const base = fakeSpawn();
  let probes = 0;
  const spawn = (command, args, options) => {
    if (args.length === 1 && args[0] === "--version" && /pnpm/.test(String(command)) && probes++ === 0) {
      return new Promise((resolve) => options?.signal?.addEventListener("abort", () => resolve({ status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true }), { once: true }));
    }
    return base(command, args, options);
  };
  const result = await runScans(plan, { ...deps({ ...fs, spawn }), probeTimeoutMs: 100 });
  assert.ok(probes >= 2, `the timed-out probe was retried (${probes} probe call(s))`);
  assert.ok(!result.scans.some((r) => /missing or not runnable|did not answer/.test(String(r.detail ?? ""))), JSON.stringify(result.scans.map((r) => [r.id, r.status, r.detail])));
});

// ---- a native Class A Cargo scan writes nothing into the tree it reads ----
// Real: the planner and the scan runner over a committed repository, and `git status`. Injected: the runner's spawn, which leaves what
// real cargo leaves in its output directory. Nothing starts a real cargo.
{
  const fs = fsModule;
  const FILES = {
    "crates/foo/Cargo.toml": '[package]\nname = "foo"\nversion = "1.2.3"\nlicense = "MIT"\nedition = "2021"\n',
    "crates/foo/CHANGELOG.md": "## 1.2.3\n- x\n",
    "crates/foo/src/lib.rs": "pub fn f() {}\n",
    "Cargo.lock": "version = 4\n",
    "ci/advisory-exceptions.json": JSON.stringify({ schema: 1, exceptions: [] }),
    "deny.toml": '[advisories]\nunmaintained = "workspace"\nyanked = "deny"\nignore = []\n',
    ".cargo/audit.toml": "[advisories]\nignore = []\n",
    // Outside RightKit a repository commits its fixed build definition: the list of every Cargo workspace.
    "ci/gate.config.json": JSON.stringify({ cargoWorkspaces: ["crates/foo"] }),
  };

  /** A committed repository, and a scratch root outside it. */
  const fixture = (t) => {
    const base = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-cargo-read-")));
    t.after(() => fs.rmSync(base, { recursive: true, force: true }));
    const repo = path.join(base, "repo"); fs.mkdirSync(repo);
    const git = (...a) => { const r = spawnSync("git", a, { cwd: repo, encoding: "utf8" }); assert.equal(r.status, 0, r.stderr); return r.stdout.trim(); };
    git("init", "-q", "-b", "main"); git("config", "user.email", "t@example.test"); git("config", "user.name", "t");
    for (const [rel, body] of Object.entries(FILES)) { fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true }); fs.writeFileSync(path.join(repo, rel), body); }
    git("add", "-A"); git("commit", "-q", "-m", "c");
    const scratch = path.join(base, "scratch"); fs.mkdirSync(scratch);
    const clean = () => assert.equal(git("status", "--porcelain", "--ignored"), "", "the scanned tree is exactly the commit");
    return { base, repo, scratch, clean };
  };

  const inside = (child, parent) => { const rel = path.relative(parent, child); return rel === "" || !(rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)); };

  /** The Class A Cargo scans of the tree, planned as a direct host plans them. */
  const cargoScans = (tree) => {
    const planned = planScans({ changed: ["crates/foo/src/lib.rs", "crates/foo/Cargo.toml"], contentRoot: tree, liveRoot: tree, platform: process.platform, cargoCommand: ["cargo"] });
    const scans = planned.scans.filter((s) => s.class === "A" && s.tool === "cargo");
    assert.deepEqual(scans.map((s) => s.id), ["cargo-metadata", "cargo-package-list:foo", "cargo-deny", "cargo-audit"]);
    return { ...planned, scans };
  };

  const digest = (tool) => crypto.createHash("sha256").update(`${tool} enrolled bytes`).digest("hex");
  const POLICY = Object.freeze(Object.fromEntries(["cargo-deny", "cargo-audit"].map((tool) => [tool, { path: `/opt/rk-tools/${tool}/${tool}`, sha256: digest(tool), version: "1.0.0" }])));
  const TOOL_OPS = { realpath: (p) => p, stat: () => ({ isFile: () => true, mode: 0o755 }), digestFile: (p) => digest(path.posix.basename(p)) };

  /**
   * A recording stand-in for cargo. A version probe answers; any other call is logged with its directory and the CARGO_TARGET_DIR it was given,
   * and leaves what real cargo leaves where it keeps its output (CARGO_TARGET_DIR, else <cwd>/target): .rustc_info.json.
   */
  const recordingCargo = ({ fail = [] } = {}) => {
    const calls = [];
    const spawn = (command, args, options = {}) => {
      const name = path.basename(command).replace(/\.exe$/, "");
      if (args.at(-1) === "--version") return { status: 0, stdout: `${name} 1.0.0\n`, stderr: "" };
      const target = options.env?.CARGO_TARGET_DIR;
      calls.push({ command, sub: args.find((a) => !a.startsWith("-") && a !== "cargo"), args, cwd: options.cwd, target });
      if (name === "cargo") {
        const out = target ?? path.join(options.cwd, "target");
        fs.mkdirSync(out, { recursive: true }); fs.writeFileSync(path.join(out, ".rustc_info.json"), "{}\n");
      }
      if (fail.some((f) => args.includes(f))) return { status: 1, stdout: "", stderr: "boom\n" };
      return { status: 0, stdout: args.includes("metadata") ? "{}" : "", stderr: "" };
    };
    return { spawn, calls };
  };

  const runOptions = (f, over = {}) => ({
    classes: ["A"], env: {}, execPath: "node", toolPolicy: POLICY, toolOps: TOOL_OPS, cargoReadTargetRoot: f.scratch,
    ensureAdvisoryDb: () => "/cache/advisory-db/pinned", prepareDenyOverlay: () => ({ configPath: path.join(f.base, "deny-overlay.toml"), cleanup() {} }), ...over,
  });

  test("Class A Cargo scans run natively get an output directory of their own outside the tree they read, which stays exactly the commit", async (t) => {
    const f = fixture(t);
    const cargo = recordingCargo();
    const result = await runScans(cargoScans(f.repo), { ...runOptions(f), spawn: cargo.spawn });
    assert.equal(result.ok, true, JSON.stringify(scanFailures(result)));
    assert.deepEqual(result.scans.map((s) => [s.id, s.status]), [["cargo-metadata", "pass"], ["cargo-package-list:foo", "pass"], ["cargo-deny", "pass"], ["cargo-audit", "pass"]]);
    // metadata, package --list, deny's own fetch and metadata and then deny itself, audit: every call, not only the scan's main one, is bound outside.
    assert.deepEqual(cargo.calls.map((c) => c.sub), ["metadata", "package", "fetch", "metadata", "deny", "audit"]);
    for (const c of cargo.calls) {
      assert.equal(typeof c.target, "string", `${c.args.join(" ")} was given an output directory`);
      assert.ok(!inside(c.target, f.repo), `${c.target} is outside the scanned tree`);
      assert.ok(inside(c.target, f.scratch), `${c.target} is under the gate's scratch root`);
    }
    f.clean();
    assert.deepEqual(fs.readdirSync(f.scratch), [], "every scan's output directory is removed when the scan ends");
  });

  test("each concurrent scan has its own output directory, removed after a failing scan too", async (t) => {
    const f = fixture(t);
    const cargo = recordingCargo({ fail: ["package"] });
    const result = await runScans(cargoScans(f.repo), { ...runOptions(f), spawn: cargo.spawn, jobs: 4 });
    assert.equal(result.scans.find((s) => s.id === "cargo-package-list:foo").status, "fail");
    assert.equal(result.scans.find((s) => s.id === "cargo-metadata").status, "pass");
    const dirs = new Set(cargo.calls.map((c) => c.target));
    assert.equal(dirs.size, 4, "metadata, package list, deny and audit each ran in a directory of their own");
    f.clean();
    assert.deepEqual(fs.readdirSync(f.scratch), []);
  });

  test("an output root inside the scanned tree is refused: the scan fails by name, cargo never runs, and nothing is left behind", async (t) => {
    const f = fixture(t);
    for (const root of [f.repo, path.join(f.repo, "crates", "foo")]) {
      const cargo = recordingCargo();
      const result = await runScans(cargoScans(f.repo), { ...runOptions(f, { cargoReadTargetRoot: root }), spawn: cargo.spawn });
      assert.equal(result.ok, false);
      assert.deepEqual([...new Set(result.scans.map((s) => s.code))], ["CARGO_READ_TARGET"], root);
      assert.match(result.scans[0].detail, /would be inside .*; the gate's temp folder must lie outside the repository/);
      assert.deepEqual(cargo.calls, [], "a refused directory means no cargo call at all");
      f.clean();
    }
  });

  test("cargoReadTargetDir: a unique directory under the root, refused (and removed) when it resolves into a root, symlinks followed", (t) => {
    const f = fixture(t);
    const a = cargoReadTargetDir({ tmpRoot: f.scratch, roots: [f.repo, undefined, null] });
    const b = cargoReadTargetDir({ tmpRoot: f.scratch, roots: [f.repo] });
    assert.notEqual(a, b);
    for (const dir of [a, b]) { assert.ok(fs.statSync(dir).isDirectory()); assert.equal(path.dirname(dir), f.scratch); assert.match(path.basename(dir), /^rk-cargo-read-/); }
    const link = path.join(f.base, "scratch-link");
    fs.symlinkSync(f.repo, link, "dir");
    assert.throws(() => cargoReadTargetDir({ tmpRoot: link, roots: [f.repo] }), /would be inside/);
    assert.deepEqual(fs.readdirSync(f.repo).filter((n) => n.startsWith("rk-cargo-read-")), [], "the refused directory was removed");
    assert.throws(() => cargoReadTargetDir({ tmpRoot: path.join(f.base, "absent"), roots: [f.repo] }), /ENOENT/, "an unusable root fails, never falls back to the scanned tree");
  });
}
