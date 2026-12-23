import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import crypto from "node:crypto";
import { execFileSync } from "node:child_process";
import { fileURLToPath, pathToFileURL } from "node:url";
import { CHECKER_DIR, FEED_NOT_READ, PER_FILE_INPUTS, TOOL_FINGERPRINTS, VERSION_FEED, cargoLayoutWord, cargoPackageReads, cargoWorkspace, checkerFeed, checkerFiles, checkerLock, checkerFingerprint, checkerIdentity, feedReads, outsideReads, parseJsonc, perFileKeyWord, perFileReads, tsconfigReach, tscReads, watchOpens } from "./check-reads.mjs";
import { generateQualificationPlan } from "./qualification-plan.mjs";
import { PER_FILE, generateSteps, holdToReads, lockRootsOf, plan, scanCommand, trackedFiles, trackedLinks, tscOpens } from "./scan-steps.mjs";
import { TSC_PROJECT, runScans } from "../deterministic-scans.mjs";
import { codeClosure } from "../code-closure.mjs";
import { loadTomlParse } from "../toml-parser.mjs";
import { needsRealHost, realHost } from "../test-support/real-host.mjs";

// bogusyogi/orthic#36 (reviewer's conditions, comment 7644173975): a Class A check may say it reads less than the
// repository only where that is shown, held on every run, and keyed on the checker's code and the tools.

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..", "..");
const RUNNER = "node packages/release/cli/right-release.mjs";
// RightKit owes two installed-app suites. A standalone gate list must still
// refuse this repository. Use the production qualification plan so those
// obligations stay visible while exercising the gate's actual read sets.
const expectedQa = ["test:rust:desktop-app-template/qa-e2e:rightapp-qa-e2e", "test:rust:e2e-app:rke2e-engine"];
let rootPlan;
function repositoryPlan(fingerprints) {
  if (rootPlan && !fingerprints) return rootPlan;
  const result = generateQualificationPlan(ROOT, "linux", { runner: RUNNER, fingerprints });
  const suites = result.stages.filter((s) => s.kind === "installed-qa").map((s) => s.id);
  for (const id of expectedQa) assert.equal(suites.filter((s) => s === id).length, 1, id);
  assert.equal(result.source.commit, execFileSync("git", ["rev-parse", "HEAD"], { cwd: ROOT, encoding: "utf8" }).trim());
  assert.ok(result.trustedPreflight.some((s) => s.id === "generated-docs" && s.cwd === "trusted-root"));
  if (!fingerprints) rootPlan = result;
  return result;
}

test("publish route retains installed QA in the qualification plan and refuses a standalone omission", () => {
  const result = repositoryPlan();
  assert.throws(() => generateSteps(ROOT, { host: "linux", runner: RUNNER }), (error) =>
    error.message.includes("required qualification work") && expectedQa.every((id) => error.message.includes(id)));
  console.log("rightkit-qualification-plan " + JSON.stringify({ source: result.source, stages: result.stages.map((s) => s.id), standaloneRefused: true }));
});

const under = (file, dir) => dir === "." || file === dir || file.startsWith(`${dir}/`);
const temp = (t, prefix = "rk-reads-") => { const dir = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), prefix)); t.after(() => fs.rmSync(dir, { recursive: true, force: true })); return dir; };
const writer = (dir) => (f, text) => { fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true }); fs.writeFileSync(path.join(dir, f), typeof text === "string" ? text : `${JSON.stringify(text, null, 2)}\n`); };

// ---- the checker's own code and the tools (conditions a and b) ----

test("the checker's code: every file the CLI imports is in the set its identity is made of, and none is outside the package", () => {
  const files = new Set(checkerFiles());
  const closure = codeClosure([path.join(CHECKER_DIR, "cli", "right-release.mjs")], CHECKER_DIR).map((f) => f.name);
  assert.ok(closure.length > 100, `the CLI's import closure is ${closure.length} files`);
  assert.deepEqual(closure.filter((f) => f.startsWith("../")), [], "the CLI imports nothing outside its package");
  assert.deepEqual(closure.filter((f) => !files.has(f)), [], "every imported file is part of the identity");
  for (const f of ["gate/scan-steps.mjs", "gate/check-reads.mjs", "deterministic-scans.mjs", "package.json"]) assert.ok(files.has(f), f);
  assert.deepEqual([...files].filter((f) => /\.test\.mjs$|\.md$|^fixtures\/|^test-support\/|(^|\/)node_modules\//.test(f)), [], "no test, prose, fixture or installed file");
});

test("the checker's identity changes with its code and its data, and not with a test, prose or a fixture", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("cli/right-release.mjs", "export const a = 1;\n");
  write("policy.json", { a: 1 });
  write("x.test.mjs", "// test\n");
  write("README.md", "prose\n");
  write("fixtures/f.json", { f: 1 });
  write("test-support/v.json", { v: 1 });
  write("node_modules/dep/index.js", "x\n");
  const first = checkerIdentity(dir);
  assert.match(first, /^[0-9a-f]{32}$/);
  assert.deepEqual(checkerFiles(dir), ["cli/right-release.mjs", "policy.json"]);
  for (const f of ["x.test.mjs", "README.md", "fixtures/f.json", "test-support/v.json", "node_modules/dep/index.js"]) { write(f, "changed\n"); assert.equal(checkerIdentity(dir), first, f); }
  write("policy.json", { a: 2 });
  const second = checkerIdentity(dir);
  assert.notEqual(second, first, "data the checker reads");
  write("cli/right-release.mjs", "export const a = 2;\n");
  const third = checkerIdentity(dir);
  assert.notEqual(third, second, "code");
  write("gate/new.mjs", "export {};\n");
  assert.notEqual(checkerIdentity(dir), third, "a new file");
  const fourth = checkerIdentity(dir);
  fs.renameSync(path.join(dir, "policy.json"), path.join(dir, "policy2.json"));
  assert.notEqual(checkerIdentity(dir), fourth, "the same bytes under another name");
  assert.equal(checkerFingerprint(dir), `echo right-release-checker-${checkerIdentity(dir)}`);
});

test("every check's key holds the tools on the machine and the checker's code: the step list names them as fingerprints", () => {
  assert.deepEqual([...TOOL_FINGERPRINTS], ["node --version", "pnpm --version"]);
  // In this repository the version feed is a file of the commit, so the checker's word leaves it out.
  const word = checkerFingerprint(undefined, { without: [VERSION_FEED] });
  assert.notEqual(word, checkerFingerprint());
  const list = repositoryPlan(["rustc --version", "node --version"]).gate;
  assert.deepEqual(list.fingerprints, ["node --version", "pnpm --version", word, "rustc --version"]);
  assert.deepEqual(repositoryPlan().gate.fingerprints, ["node --version", "pnpm --version", word]);
});

// ---- the version feed ----

test("the checker's word can leave a file of its folder out, and then only that file's changes are not in it", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("cli/right-release.mjs", "export const a = 1;\n");
  write(VERSION_FEED, { npm: { a: "1.0.0" } });
  write("gate/rightkit-versions.json", { other: 1 });
  const whole = checkerIdentity(dir);
  const without = () => checkerIdentity(dir, { without: [VERSION_FEED] });
  const first = without();
  assert.match(first, /^[0-9a-f]{32}$/);
  assert.notEqual(first, whole);
  assert.equal(checkerIdentity(dir, { without: [] }), whole);
  assert.equal(checkerIdentity(dir, { without: ["no-such-file.json"] }), whole, "a name the folder does not hold");
  write(VERSION_FEED, { npm: { a: "1.0.1" } });
  assert.equal(without(), first, "the feed changed");
  assert.notEqual(checkerIdentity(dir), whole, "and the whole word saw it");
  fs.rmSync(path.join(dir, VERSION_FEED));
  assert.equal(without(), first, "the feed taken away");
  write("gate/rightkit-versions.json", { other: 2 });
  const second = without();
  assert.notEqual(second, first, "a file of the same name in another folder is not the feed");
  write("cli/right-release.mjs", "export const a = 2;\n");
  assert.notEqual(without(), second, "code");
  assert.equal(checkerFingerprint(dir, { without: [VERSION_FEED] }), `echo right-release-checker-${without()}`);
  assert.equal(checkerFingerprint(dir), `echo right-release-checker-${checkerIdentity(dir)}`);
});

test("checkerFeed: the feed as a file of the commit, and none when the checker or the feed is not in it", (t) => {
  const repo = temp(t);
  const checker = path.join(repo, "packages", "release");
  fs.mkdirSync(checker, { recursive: true });
  const tracked = ["README.md", "packages/release/rightkit-versions.json", "packages/other/rightkit-versions.json"];
  assert.equal(checkerFeed(tracked, repo, checker), "packages/release/rightkit-versions.json");
  assert.equal(checkerFeed(tracked.filter((f) => !f.startsWith("packages/release/")), repo, checker), null, "the commit does not hold the feed");
  assert.equal(checkerFeed(["rightkit-versions.json"], repo, checker), null, "a feed at the root is not this checker's");
  assert.equal(checkerFeed(["rightkit-versions.json"], repo, repo), "rightkit-versions.json", "the checker's folder is the repository");
  const anywhere = [...tracked, "rightkit-versions.json", "null/rightkit-versions.json"];
  assert.equal(checkerFeed(anywhere, path.join(repo, "packages", "other"), checker), null, "the checker is beside the repository");
  assert.equal(checkerFeed(anywhere, checker, repo), null, "the checker is above the repository");
  assert.equal(checkerFeed(anywhere, checker, path.join(repo, "packages")), null, "the checker is the folder that holds the repository");
  assert.equal(checkerFeed(tracked, undefined, checker), null, "the repository is not known");
  // In this repository the checker is at packages/release.
  assert.equal(checkerFeed(trackedFiles(ROOT), ROOT), "packages/release/rightkit-versions.json");
});

test("feedReads: a check that reads less than the repository names the feed unless its rule is shown not to open it", () => {
  const feed = "packages/release/rightkit-versions.json";
  assert.deepEqual(feedReads("a-new-rule", ["zeta", "docs/a.md"], feed), ["docs/a.md", feed, "zeta"], "added, in order");
  const same = (rule, reads, f, why) => assert.equal(feedReads(rule, reads, f), reads, why);
  same("a-new-rule", ["docs/a.md"], null, "the feed is not a file of the commit");
  same("a-new-rule", ["."], feed, "the repository holds it");
  same("a-new-rule", ["packages/release"], feed, "a folder it reads holds it");
  same("a-new-rule", ["docs", feed], feed, "it names it already");
  for (const rule of FEED_NOT_READ) same(rule, ["docs/a.md"], feed, rule);
  assert.deepEqual(feedReads("a-new-rule", ["packages/release/rightkit-versions.json.bak", "packages/rel"], feed), ["packages/rel", feed, "packages/release/rightkit-versions.json.bak"], "a name that only begins the same does not hold it");
  assert.deepEqual([...FEED_NOT_READ], ["cargo-package-list", "changelog-version", "json-parse", "node-check", "ownership-catalog", "rustfmt", "signing-receipt-in-snapshot", "toml-parse", "tsc", "yaml-parse"]);
});

test("on this repository a change to the version feed alone runs the checks that read it, and no other", () => {
  const feed = "packages/release/rightkit-versions.json";
  const list = repositoryPlan().gate;
  const rule = (c) => c.id.split(":")[0];
  const holds = (c) => c.reads.some((p) => under(feed, p));
  // Every check either reads the feed or is of a rule shown not to open it.
  assert.deepEqual(list.checks.filter((c) => !holds(c) && !FEED_NOT_READ.includes(rule(c))).map((c) => c.id), []);
  // The checks a feed-only change runs again: those that read the repository, the feed's own check, the type
  // checks that read packages/release, and json-parse on that one file (its other files keep their pass).
  const again = list.checks.filter(holds);
  const whole = again.filter((c) => c.reads.includes("."));
  const narrow = again.filter((c) => !c.reads.includes("."));
  assert.deepEqual(list.checks.filter((c) => c.reads.includes(".")).length, whole.length);
  assert.deepEqual([...new Set(narrow.map(rule))].sort(), ["json-parse", "rightkit-version-feed", "tsc"]);
  assert.ok(narrow.filter((c) => rule(c) === "tsc").every((c) => c.reads.includes("packages/release")), "a type check holds the feed only through the release package's folder");
  assert.ok(again.length < list.checks.length / 8, `${again.length} of ${list.checks.length} checks read the feed`);
  // json-parse is a per-file rule: the feed is one of the files it parses, not one that decides how it parses.
  const json = list.checks.find((c) => c.id === "json-parse");
  assert.ok(json.files.some((p) => p === "*.json" || p.endsWith(".json")), "json-parse runs on .json files");
  // No cargo listing, changelog check or parser of another kind reads it.
  for (const r of ["cargo-package-list", "changelog-version", "toml-parse", "yaml-parse", "node-check", "rustfmt", "ownership-catalog", "signing-receipt-in-snapshot"]) {
    assert.deepEqual(list.checks.filter((c) => rule(c) === r && holds(c)).map((c) => c.id), [], r);
  }
});

// ---- tsconfig.json ----

test("parseJsonc reads comments and trailing commas, and leaves what is inside a string alone", () => {
  assert.deepEqual(parseJsonc('﻿{\n  // one\n  "a": "x // not a comment, } ] /* nor this */", /* two */\n  "b": [1, 2, ],\n  "c": { "d": "e\\"f", },\n}\n'),
    { a: "x // not a comment, } ] /* nor this */", b: [1, 2], c: { d: 'e"f' } });
  assert.deepEqual(parseJsonc('{"a":[1 , // tail\n ], "b": 2}'), { a: [1], b: 2 });
  assert.throws(() => parseJsonc("{ a: 1 }"));
  assert.throws(() => parseJsonc('{ "a": 1,, }'));
});

test("tsconfigReach: the chain of extended files and the fixed start of every pattern, from the repository's root", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("packages/a/tsconfig.json", '{\n  // comments are allowed\n  "extends": ["./base.json", "@tsconfig/node22/tsconfig.json"],\n  "include": ["src/**/*", "../b/src/*.d.ts"],\n  "files": ["env.d.ts"],\n  "references": [{ "path": "../c" }],\n}\n');
  write("packages/a/base.json", { extends: "../../tsconfig.base", compilerOptions: { baseUrl: ".", paths: { "@x/*": ["../d/src/*"] }, typeRoots: ["../../node_modules/@types"], rootDirs: ["gen"] } });
  write("tsconfig.base.json", { compilerOptions: { strict: true } });
  assert.deepEqual(tsconfigReach(dir, "packages/a"), {
    ok: true,
    configs: ["packages/a/base.json", "packages/a/tsconfig.json", "tsconfig.base.json"],
    paths: ["node_modules/@types", "packages/a", "packages/a/env.d.ts", "packages/a/gen", "packages/a/src", "packages/b/src", "packages/c", "packages/d/src"],
  });
  // No include: the compiler takes the package's own folder, which the check reads anyway.
  write("packages/e/tsconfig.json", { compilerOptions: {} });
  assert.deepEqual(tsconfigReach(dir, "packages/e"), { ok: true, configs: ["packages/e/tsconfig.json"], paths: [] });
});

test("tsconfigReach: what cannot be placed is not guessed", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  const reach = (name, config) => { write(`packages/${name}/tsconfig.json`, config); return tsconfigReach(dir, `packages/${name}`); };
  assert.equal(reach("bad", "{ not json").ok, false);
  assert.equal(reach("list", "[]").ok, false);
  assert.equal(reach("missing", { extends: "./nowhere.json" }).ok, false);
  assert.equal(reach("above", { include: ["../../../elsewhere/**"] }).ok, false);
  assert.equal(reach("absolute", { files: ["/etc/x.d.ts"] }).ok, false);
  assert.equal(reach("template", { include: ["${configDir}/src"] }).ok, false);
  assert.equal(reach("extends-above", { extends: "../../../tsconfig.json" }).ok, false);
  assert.equal(tsconfigReach(dir, "packages/none").ok, false, "no tsconfig.json");
  assert.match(reach("missing", { extends: "./nowhere.json" }).why, /nowhere\.json/);
  // A folder above the repository is not read at all, whatever is there.
  assert.deepEqual(tsconfigReach(dir, "..", { read: () => "{}" }), { ok: false, why: "../tsconfig.json is outside the repository" });
  assert.deepEqual(tsconfigReach(dir, "/etc", { read: () => "{}" }), { ok: false, why: "/etc/tsconfig.json is outside the repository" });
});

test("tsconfigReach: two files that extend each other are each read once", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("packages/ring/tsconfig.json", { extends: "./other.json", include: ["src"] });
  write("packages/ring/other.json", { extends: "./tsconfig.json", include: ["types"] });
  assert.deepEqual(tsconfigReach(dir, "packages/ring"), { ok: true, configs: ["packages/ring/other.json", "packages/ring/tsconfig.json"], paths: ["packages/ring/src", "packages/ring/types"] });
});

// ---- tsc:<package> ----

const lock = (dir) => [`${dir}/package.json`, `${dir}/pnpm-lock.yaml`];

test("tscReads: the package, the workspace packages the row names, and its install's files; `.` when that cannot be shown", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("packages/a/tsconfig.json", { include: ["src"] });
  write("packages/out/tsconfig.json", { include: ["src", "../elsewhere/src"] });
  write("packages/sib/tsconfig.json", { include: ["src", "../b/types"] });
  write("packages/ext/tsconfig.json", { extends: "../../tsconfig.base.json" });
  write("tsconfig.base.json", {});
  write("packages/types/tsconfig.json", { compilerOptions: { typeRoots: ["../../node_modules/@types", "./node_modules/@types"] }, include: ["src"] });
  write("app/tsconfig.json", {});
  write("tsconfig.json", {});
  const tracked = ["package.json", "pnpm-lock.yaml", "pnpm-workspace.yaml", "app/package.json", "app/pnpm-lock.yaml", "packages/a/package.json"];
  const ctx = { root: dir, tracked, lockRoots: lockRootsOf(tracked) };
  assert.deepEqual(ctx.lockRoots, [".", "app"]);
  const row = (cwd, tscWorkspace) => ({ id: "tsc:x", cwd, ...(tscWorkspace ? { tscWorkspace } : {}) });
  assert.deepEqual(tscReads(row("packages/a", ["packages/c", "packages/b"]), ctx), ["package.json", "packages/a", "packages/b", "packages/c", "pnpm-lock.yaml", "pnpm-workspace.yaml"]);
  assert.deepEqual(tscReads(row("packages/a"), ctx), ["package.json", "packages/a", "pnpm-lock.yaml", "pnpm-workspace.yaml"]);
  // The nearest lockfile above the package is its install; a file that is not in the commit is not named.
  assert.deepEqual(tscReads(row("app"), ctx), ["app", ...lock("app")].sort());
  // A tsconfig that reaches a declared sibling is inside the read set; one that reaches anywhere else is not.
  assert.deepEqual(tscReads(row("packages/sib", ["packages/b"]), ctx), ["package.json", "packages/b", "packages/sib", "pnpm-lock.yaml", "pnpm-workspace.yaml"]);
  assert.deepEqual(tscReads(row("packages/sib"), ctx), ["."]);
  // Installed types are the install's, wherever its node_modules is: the lockfile the check reads decides them.
  assert.deepEqual(tscReads(row("packages/types"), ctx), ["package.json", "packages/types", "pnpm-lock.yaml", "pnpm-workspace.yaml"]);
  assert.deepEqual(tscReads(row("packages/out", ["packages/b"]), ctx), ["."]);
  assert.deepEqual(tscReads(row("packages/ext", ["packages/b"]), ctx), ["."], "a tsconfig it extends is outside its folders");
  assert.deepEqual(tscReads(row("packages/none"), ctx), ["."], "no tsconfig.json to read");
  assert.deepEqual(tscReads(row("."), ctx), ["."], "the repository's root is the repository");
  assert.deepEqual(tscReads(row(undefined), ctx), ["."]);
  assert.deepEqual(tscReads(row("packages/a", ["."]), ctx), ["."]);
  assert.deepEqual(tscReads(row("packages/a"), { ...ctx, lockRoots: ["app"] }), ["."], "no lockfile above it");
  assert.deepEqual(tscReads(row("packages/a"), { ...ctx, lockRoots: undefined }), ["."]);
});

test("outsideReads: a file is judged by the folder it really is in; installed files and the machine's own are not the commit's", (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("packages/a/src/index.ts", "");
  write("packages/b/src/index.ts", "");
  write("packages/z/src/index.ts", "");
  write("node_modules/typescript/lib/lib.d.ts", "");
  fs.mkdirSync(path.join(dir, "packages/a/node_modules/@m"), { recursive: true });
  fs.symlinkSync(path.join(dir, "packages/z"), path.join(dir, "packages/a/node_modules/@m/z"), "dir");
  const reads = ["packages/a", "packages/b", "pnpm-lock.yaml"];
  const at = (f) => path.join(dir, f);
  assert.deepEqual(outsideReads([at("packages/a/src/index.ts"), at("packages/b/src/index.ts"), at("node_modules/typescript/lib/lib.d.ts"), "/usr/lib/node/lib.d.ts", "", "packages/a/src/index.ts"], reads, dir), []);
  // Through the link in node_modules the file is packages/z's, which the check does not say it reads.
  assert.deepEqual(outsideReads([at("packages/a/node_modules/@m/z/src/index.ts"), at("packages/a/src/index.ts")], reads, dir), ["packages/z/src/index.ts"]);
  // A file that really is in a node_modules folder is installed, under whichever package the folder is.
  write("packages/q/node_modules/dep/index.d.ts", "");
  assert.deepEqual(outsideReads([at("packages/q/node_modules/dep/index.d.ts"), at("packages/q/index.ts")], reads, dir), ["packages/q/index.ts"]);
  assert.deepEqual(outsideReads([at("packages/bb/x.ts"), at("README.md"), at("packages/a.ts")], reads, dir), ["README.md", "packages/a.ts", "packages/bb/x.ts"]);
  assert.deepEqual(outsideReads([at("packages/z/src/index.ts")], ["."], dir), []);
});

test("a missing file under an alias of the repository still counts as a read", (t) => {
  const dir = temp(t);
  const root = path.join(dir, "actual");
  const alias = path.join(dir, "alias");
  fs.mkdirSync(root);
  fs.symlinkSync(root, alias, "junction");
  assert.deepEqual(outsideReads([path.join(alias, "missing", "index.ts")], ["src"], alias), ["missing/index.ts"]);
});

// ---- the step list, in a repository of its own: what makes a type check run again ----

function workspace(t) {
  const dir = temp(t, "rk-reads-ws-");
  const write = writer(dir);
  write("package.json", { name: "mini", private: true, packageManager: "pnpm@10.0.0" });
  write("pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
  write("pnpm-workspace.yaml", "packages:\n  - packages/*\n");
  write("README.md", "mini\n");
  // a declares b, b declares c as a peer, e declares d for development and c as optional: each kind of dependency counts.
  // c names itself, which is no dependency on another package.
  const manifests = { a: { dependencies: { "@mini/b": "workspace:*" } }, b: { peerDependencies: { "@mini/c": "workspace:*" } }, c: { devDependencies: { "@mini/c": "workspace:*" } }, d: {}, e: { devDependencies: { "@mini/d": "workspace:*" }, optionalDependencies: { "@mini/c": "workspace:*" } } };
  for (const [name, deps] of Object.entries(manifests)) {
    write(`packages/${name}/package.json`, { name: `@mini/${name}`, version: "1.0.0", ...deps, exports: { ".": { types: "./dist/index.d.ts", default: "./dist/index.js" } } });
    write(`packages/${name}/tsconfig.json`, { compilerOptions: { strict: true }, include: ["src"] });
    write(`packages/${name}/src/index.ts`, `export const ${name} = 1;\n`);
  }
  const git = (...args) => execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
  git("init", "-q", "-b", "main");
  const commit = (message) => { git("add", "-A"); git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", message); return git("rev-parse", "HEAD"); };
  // The gate's key for a whole check: its command and the object of each path it reads at the commit
  // (RustRight classa.go planChecks, commit.go objectIDs: the root tree for `.`, a tree or a blob, or absent).
  const object = (sha, p) => { try { return git("rev-parse", "--verify", "--quiet", p === "." ? `${sha}^{tree}` : `${sha}:${p}`); } catch { return "absent"; } };
  const keys = (sha) => {
    const { list } = generateSteps(dir, { host: "linux", runner: "right-release" });
    return new Map(list.checks.map((c) => [c.id, crypto.createHash("sha256").update(JSON.stringify([c.cmd, c.reads.map((p) => [p, object(sha, p)])])).digest("hex")]));
  };
  return { dir, write, commit, keys };
}
const changed = (before, after) => [...after.keys()].filter((id) => before.get(id) !== after.get(id)).sort();

test("a change to a package re-runs the type checks of the packages that depend on it, and no other type check", (t) => {
  const { dir, write, commit, keys } = workspace(t);
  let before = keys(commit("one"));
  const typed = [...before.keys()].filter((id) => id.startsWith("tsc:")).sort();
  assert.deepEqual(typed, ["tsc:mini-a", "tsc:mini-b", "tsc:mini-c", "tsc:mini-d", "tsc:mini-e"]);
  const whole = [...before.keys()].filter((id) => !id.startsWith("tsc:")).sort();
  assert.ok(whole.includes("app-rules"));
  const step = (file, text, expected, why) => {
    write(file, text);
    const after = keys(commit(file));
    assert.deepEqual(changed(before, after).filter((id) => id.startsWith("tsc:")), expected, why);
    assert.ok(changed(before, after).includes("app-rules"), "a check that reads the repository runs again on any change");
    before = after;
  };
  step("packages/c/src/index.ts", "export const c = 2;\n", ["tsc:mini-a", "tsc:mini-b", "tsc:mini-c", "tsc:mini-e"], "c is read by b and by e, and through b by a");
  step("packages/b/src/extra.ts", "export const extra = 1;\n", ["tsc:mini-a", "tsc:mini-b"], "a new file in b");
  step("packages/a/src/index.ts", "export const a = 2;\n", ["tsc:mini-a"], "a is read by nothing else");
  step("packages/d/tsconfig.json", '{ "compilerOptions": { "strict": false }, "include": ["src"] }\n', ["tsc:mini-d", "tsc:mini-e"], "d is read by e");
  step("README.md", "mini, changed\n", [], "no type check reads the README");
  step("docs/notes.md", "notes\n", [], "nor a new folder");
  step("pnpm-lock.yaml", "lockfileVersion: '9.0'\n# changed\n", typed, "the lockfile is every package's install");
  step("package.json", '{ "name": "mini", "private": true, "packageManager": "pnpm@10.1.0" }\n', typed, "the root manifest names the package manager");
  // A package that starts to depend on another reads it from that commit on.
  step("packages/d/package.json", JSON.stringify({ name: "@mini/d", version: "1.0.0", dependencies: { "@mini/c": "workspace:*" }, exports: { ".": { types: "./dist/index.d.ts" } } }), ["tsc:mini-d", "tsc:mini-e"], "d's own manifest, which e reads with the rest of d");
  step("packages/c/src/index.ts", "export const c = 3;\n", typed, "and now c is read by d too");
  // The planner maps the declared packages and no other, so an undeclared import cannot resolve to a folder the row does not read.
  const rows = new Map(plan(dir).scans.filter((s) => s.id.startsWith("tsc:")).map((s) => [s.id, s.tscWorkspace ?? null]));
  assert.deepEqual([...rows], [["tsc:mini-a", ["packages/b", "packages/c"]], ["tsc:mini-b", ["packages/c"]], ["tsc:mini-c", null], ["tsc:mini-d", ["packages/c"]], ["tsc:mini-e", ["packages/c", "packages/d"]]]);
  // Two packages that declare each other: each maps the other, and neither maps itself.
  write("packages/c/package.json", { name: "@mini/c", version: "1.0.0", dependencies: { "@mini/d": "workspace:*" }, exports: { ".": { types: "./dist/index.d.ts" } } });
  commit("a ring");
  const ring = new Map(plan(dir).scans.filter((s) => s.id.startsWith("tsc:")).map((s) => [s.id, s.tscWorkspace ?? null]));
  assert.deepEqual([ring.get("tsc:mini-c"), ring.get("tsc:mini-d")], [["packages/d"], ["packages/c"]]);
});

test("a tsconfig that starts to reach outside its package's folders puts the check back on the whole repository", (t) => {
  const { dir, write, commit } = workspace(t);
  commit("one");
  const reads = () => new Map(generateSteps(dir, { host: "linux", runner: "right-release" }).list.checks.map((c) => [c.id, c.reads]));
  assert.deepEqual(reads().get("tsc:mini-c"), ["package.json", "packages/c", "pnpm-lock.yaml", "pnpm-workspace.yaml"]);
  write("packages/c/tsconfig.json", { include: ["src", "../../shared/**/*.ts"] });
  commit("reach");
  assert.deepEqual(reads().get("tsc:mini-c"), ["."]);
  assert.deepEqual(reads().get("tsc:mini-d"), ["package.json", "packages/d", "pnpm-lock.yaml", "pnpm-workspace.yaml"], "the others keep theirs");
});

// ---- held on every run (condition c) ----

test("holdToReads: a type check that opens a file outside its reads fails, with the files; one that cannot be listed did not run", async (t) => {
  const { dir, commit } = workspace(t);
  commit("one");
  const rows = plan(dir).scans.filter((s) => s.class === "A");
  const a = rows.find((s) => s.id === "tsc:mini-a");
  const at = (f) => path.join(dir, f);
  const lines = [];
  const run = (opens, picked = [a]) => { lines.length = 0; return holdToReads(dir, picked, { err: (l) => lines.push(l), opens }); };
  const asked = [];
  assert.equal(await run(async (root, s) => { asked.push(s.id); return { files: [at("packages/a/src/index.ts"), at("packages/b/src/index.ts"), at("packages/c/src/index.ts"), at("node_modules/typescript/lib/lib.es5.d.ts")] }; }), 0);
  assert.deepEqual(asked, ["tsc:mini-a"]);
  assert.deepEqual(lines, []);
  assert.equal(await run(async () => ({ files: [at("packages/a/src/index.ts"), at("packages/d/src/index.ts"), at("README.md")] })), 1);
  assert.match(lines[0], /^FAIL tsc:mini-a: the type check opens 2 file\(s\) outside what it says it reads: README\.md, packages\/d\/src\/index\.ts$/);
  assert.match(lines[1], /^FAIL tsc:mini-a: it reads package\.json, packages\/a, packages\/b, packages\/c, pnpm-lock\.yaml, pnpm-workspace\.yaml\. Declare the workspace package these files belong to in packages\/a\/package\.json/);
  assert.equal(await run(async () => ({ error: "tsc is not installed" })), 2);
  assert.match(lines[0], /^scan tsc:mini-a: could not run: the files the type check opens could not be listed: tsc is not installed$/);
  // Every typed row is held, in order, and the first that fails ends it; a row that is not a type check is not asked.
  asked.length = 0;
  const typed = rows.filter((s) => s.id.startsWith("tsc:"));
  assert.equal(await run(async (root, s) => { asked.push(s.id); return { files: s.id === "tsc:mini-c" ? [at("packages/d/src/index.ts")] : [] }; }, rows), 1);
  assert.deepEqual(asked, typed.map((s) => s.id).slice(0, typed.findIndex((s) => s.id === "tsc:mini-c") + 1));
  assert.equal(await run(async () => { throw new Error("must not be asked"); }, rows.filter((s) => !s.id.startsWith("tsc:"))), 0);
  assert.equal(await run(async () => { throw new Error("must not be asked"); }, [{ ...a, id: "vitest:mini-a" }]), 0, "another rule in the same package is not a type check");
  // A row that reads the whole repository has nothing to be held to.
  assert.equal(await holdToReads(dir, [{ ...a, cwd: "." }], { err: (l) => lines.push(l), opens: async () => { throw new Error("must not be asked"); } }), 0);
});

test("tscOpens asks the compiler for the files of the same project, and an answer that is not a clean one is an error", async (t) => {
  const { dir, commit } = workspace(t);
  commit("one");
  const rows = plan(dir).scans.filter((s) => s.id.startsWith("tsc:"));
  const a = rows.find((s) => s.id === "tsc:mini-a");
  const c = rows.find((s) => s.id === "tsc:mini-c");
  assert.ok(a.args.includes(TSC_PROJECT) && !c.args.includes(TSC_PROJECT), "a package with declared packages is checked through a project of its own");
  const calls = [];
  const compiler = (answer, listing = "") => async (tool, args, options) => {
    const project = args[args.indexOf("-p") + 1];
    calls.push({ tool, args, cwd: options.cwd, project, projectThere: fs.existsSync(path.resolve(options.cwd, project)), mapped: path.isAbsolute(project) ? Object.keys(JSON.parse(fs.readFileSync(project, "utf8")).compilerOptions.paths) : null });
    fs.writeFileSync(options.stdoutFile, listing);
    return answer;
  };
  const tmpdir = temp(t, "rk-reads-tmp-");
  assert.deepEqual(await tscOpens(dir, a, { spawn: compiler({ status: 0, stdout: "", stderr: "" }, "/x/one.ts\r\n/x/two.ts\n\n"), tmpdir }), { files: ["/x/one.ts", "/x/two.ts"] });
  assert.equal(calls[0].tool, a.tool);
  assert.equal(calls[0].args.at(-1), "--listFilesOnly");
  assert.equal(calls[0].args.includes(TSC_PROJECT), false);
  assert.equal(calls[0].cwd, path.join(dir, "packages/a"));
  assert.equal(calls[0].projectThere, true);
  assert.equal(path.dirname(path.dirname(calls[0].project)), fs.realpathSync.native(tmpdir));
  assert.deepEqual(calls[0].mapped, ["@mini/b", "@mini/c"], "the project maps the declared packages and no other");
  assert.deepEqual(fs.readdirSync(tmpdir), [], "nothing is left behind");
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 0, stdout: "", stderr: "" }, "/x/c.ts\n"), tmpdir }), { files: ["/x/c.ts"] });
  assert.deepEqual(calls[1].args, [...c.args, "--listFilesOnly"]);
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 1, stdout: "", stderr: "first\nerror TS5023: Unknown compiler option\n" }, "/x/c.ts\n"), tmpdir }), { error: "error TS5023: Unknown compiler option" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: null, stdout: "", stderr: "", error: new Error("spawn pnpm ENOENT") }), tmpdir }), { error: "spawn pnpm ENOENT" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 2, stdout: "", stderr: "" }), tmpdir }), { error: "exit 2" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: compiler({ status: 0, stdout: "", stderr: "", error: new Error("cancelled") }, "/x/c.ts\n"), tmpdir }), { error: "cancelled" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: async () => null, tmpdir }), { error: "exit undefined" });
  assert.deepEqual(await tscOpens(dir, c, { spawn: async () => { throw new Error("no compiler"); }, tmpdir }), { error: "no compiler" });
  assert.deepEqual(fs.readdirSync(tmpdir), []);
});

test("scan: a rule that passed is then held to its reads, and the hold's answer is the scan's", async (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("package.json", { name: "one", private: true });
  write("good.json", { ok: true });
  execFileSync("git", ["init", "-q", "-b", "main"], { cwd: dir });
  execFileSync("git", ["add", "-A"], { cwd: dir });
  const seen = [];
  const quiet = { cwd: dir, out: () => {}, err: () => {} };
  for (const answer of [0, 1, 2]) {
    assert.equal(await scanCommand(["json-parse"], { ...quiet, hold: async (root, rows) => { seen.push([root, rows.map((s) => s.id)]); return answer; } }), answer);
  }
  assert.deepEqual(seen[0], [dir, ["json-parse"]]);
  assert.equal(seen.length, 3);
  // A rule that fails is not held: its failure is the answer.
  write("bad.json", "{ not json");
  execFileSync("git", ["add", "-A"], { cwd: dir });
  assert.equal(await scanCommand(["json-parse"], { ...quiet, hold: async () => { throw new Error("must not be asked"); } }), 1);
});

// ---- this repository ----

test("on this repository every type check names what it reads, and what it names holds its package, its declared packages and its install", () => {
  const list = repositoryPlan().gate;
  const tracked = new Set(trackedFiles(ROOT));
  const typed = list.checks.filter((c) => c.id.startsWith("tsc:"));
  const rows = new Map(plan(ROOT).scans.filter((s) => s.id.startsWith("tsc:")).map((s) => [s.id, s]));
  assert.ok(typed.length >= 40, `${typed.length} type checks`);
  assert.deepEqual(typed.filter((c) => c.reads.includes(".")).map((c) => c.id), [], "none reads the whole repository");
  for (const c of typed) {
    const row = rows.get(c.id);
    assert.ok(c.reads.includes(row.cwd), `${c.id} reads its own folder`);
    for (const d of row.tscWorkspace ?? []) assert.ok(c.reads.includes(d), `${c.id} reads ${d}`);
    assert.ok(c.reads.some((p) => /(^|\/)pnpm-lock\.yaml$/.test(p)), `${c.id} reads a lockfile`);
    for (const p of c.reads) assert.ok(tracked.has(p) || [...tracked].some((f) => f.startsWith(`${p}/`)), `${c.id} reads ${p}, which is in the commit`);
    assert.equal((row.tscWorkspace ?? []).includes(row.cwd), false, `${c.id} does not map itself`);
  }
  // An independent count of one package's declared closure, from the manifests.
  const manifest = (d) => JSON.parse(fs.readFileSync(path.join(ROOT, d, "package.json"), "utf8"));
  const byName = new Map(fs.readdirSync(path.join(ROOT, "packages")).filter((n) => fs.existsSync(path.join(ROOT, "packages", n, "package.json"))).map((n) => [manifest(`packages/${n}`).name, `packages/${n}`]));
  const declared = (d) => ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"].flatMap((k) => Object.keys(manifest(d)[k] ?? {})).filter((n) => byName.has(n)).map((n) => byName.get(n));
  const closure = (d, seen = new Set()) => { for (const n of declared(d)) if (n !== d && !seen.has(n)) { seen.add(n); closure(n, seen); } return [...seen].filter((n) => n !== d).sort(); };
  // Project tests moved out of preflight. Both the declared Node-only
  // test and opaque compile-capable scripts must retain whole-tree keys.
  assert.ok(!list.checks.some((c) => c.id.split(":")[0] === "test"));
  for (const [id, phase] of [["node", "tests"], ["npm", "b"]]) {
    const workspace = list.workspaces.find((w) => w.id === id);
    assert.deepEqual(workspace?.reads, ["."], id);
    assert.ok(workspace[phase].some((cmd) => cmd.includes(" run test")), id);
  }
  const onboarding = rows.get("tsc:rightkit-onboarding");
  assert.deepEqual(onboarding.tscWorkspace, closure("packages/onboarding"));
  assert.ok(onboarding.tscWorkspace.includes("packages/react-shell"));
  const reads = typed.find((c) => c.id === "tsc:rightkit-onboarding").reads;
  for (const [file, runs] of [["packages/react-shell/src/index.ts", true], ["packages/onboarding/package.json", true], ["pnpm-lock.yaml", true], ["packages/release/CHANGELOG.md", false], ["crates/rightkit-agent/src/lib.rs", false], [".github/workflows/ci.yml", false], ["packages/mail-ui/src/index.ts", false]]) {
    assert.equal(reads.some((r) => under(file, r)), runs, `a change to ${file} ${runs ? "runs" : "does not run"} tsc:rightkit-onboarding again`);
  }
  // The rules that are about the whole repository, and the ones whose answer changes with the day, stay on it.
  for (const id of ["app-rules", "secret-scan", "license", "cargo-deny", "cargo-audit", "pnpm-audit", "pnpm-lockfile", "advisory-exceptions", "ghsa-audit"]) {
    assert.deepEqual(list.checks.find((c) => c.id === id)?.reads, ["."], id);
  }
  // A package's own test script is project test execution, not preflight (rightkit#2382): it is no check at all, and
  // the one this repository declares as compiling nothing is kept as a test of the Node workspace, on the repository.
  assert.deepEqual(list.checks.filter((c) => c.id === "test" || c.id.startsWith("test:")).map((c) => c.id), [], "no project test is a preflight check");
  const quietTests = plan(ROOT, { platform: "linux", includeTests: true, quietTests: "local" }).scans.filter((s) => s.class === "A" && s.kind === "test");
  assert.ok(quietTests.length > 0, "this repository declares a test that compiles nothing");
  const node = list.workspaces.filter((w) => w.kind === "node");
  assert.equal(node.length, 1, "one Node workspace holds them");
  assert.deepEqual(node[0].reads, ["."]);
  assert.equal(node[0].tests.length, quietTests.length, "each is run once, after preflight");
  assert.deepEqual([node[0].b, node[0].build], [[], []], "and the Node workspace compiles nothing");
});

test("on this repository a type check opens only files inside what it reads, and one declared package fewer is caught", async (t) => {
  const row = plan(ROOT).scans.find((s) => s.id === "tsc:rightkit-onboarding");
  if (!fs.existsSync(path.join(ROOT, row.cwd, "node_modules", "typescript")) && !fs.existsSync(path.join(ROOT, "node_modules", ".bin", "tsc"))) { t.skip("the workspace is not installed here (pnpm install), so the compiler cannot list files"); return; }
  const tracked = trackedFiles(ROOT);
  const reads = tscReads(row, { root: ROOT, tracked, lockRoots: lockRootsOf(tracked) });
  const opened = await tscOpens(ROOT, row, { tmpdir: fs.realpathSync.native(os.tmpdir()) });
  assert.equal(opened.error, undefined, opened.error);
  const real = fs.realpathSync(ROOT);
  const own = opened.files.map((f) => path.relative(real, fs.realpathSync(f)).split(path.sep).join("/")).filter((f) => !f.startsWith("..") && !f.split("/").includes("node_modules"));
  assert.ok(own.some((f) => f.startsWith("packages/onboarding/")) && own.some((f) => f.startsWith("packages/react-shell/")), "it opens its own files and a declared package's");
  assert.deepEqual(outsideReads(opened.files, reads, ROOT), []);
  const without = reads.filter((r) => r !== "packages/react-shell");
  const caught = outsideReads(opened.files, without, ROOT);
  assert.ok(caught.length > 0 && caught.every((f) => f.startsWith("packages/react-shell/")), "the files of the package left out are named");
  assert.equal(await holdToReads(ROOT, [row], { err: () => {}, tracked, opens: (root, s) => tscOpens(root, s, { tmpdir: fs.realpathSync.native(os.tmpdir()) }) }), 0);
  assert.equal(await holdToReads(ROOT, [{ ...row, tscWorkspace: row.tscWorkspace.filter((d) => d !== "packages/react-shell") }], { err: () => {}, tracked, opens: async () => opened }), 1);
});

// ---- the rules the gate runs per file (condition e) ----

test("perFileReads: the files a rule checks and the files that decide how; `.` when that is not known", () => {
  const tracked = ["Cargo.toml", "README.md", "crates/a/Cargo.toml", "crates/a/src/lib.rs", "crates/a/rustfmt.toml", "crates/a/tests/.rs", "docs/a.rs.md", "package.json", "rust-toolchain", "tools/package.json", "tools/x.mjs", "tools/y.js", "vendor/upstream-files.json", ".rightkit/fixture-files.json", "data/a.json", "x/rs"];
  assert.deepEqual(perFileReads("rustfmt", ["*.rs"], tracked), [".rightkit/fixture-files.json", "Cargo.toml", "crates/a/Cargo.toml", "crates/a/rustfmt.toml", "crates/a/src/lib.rs", "rust-toolchain", "vendor/upstream-files.json"]);
  assert.deepEqual(perFileReads("node-check", ["*.mjs", "*.js", "*.cjs"], tracked), [".rightkit/fixture-files.json", "package.json", "tools/package.json", "tools/x.mjs", "tools/y.js"]);
  assert.deepEqual(perFileReads("json-parse", ["*.json"], tracked), [".rightkit/fixture-files.json", "data/a.json", "package.json", "tools/package.json", "vendor/upstream-files.json"]);
  assert.deepEqual(perFileReads("toml-parse", ["*.toml"], tracked), [".rightkit/fixture-files.json", "Cargo.toml", "crates/a/Cargo.toml", "crates/a/rustfmt.toml"]);
  assert.deepEqual(perFileReads("yaml-parse", ["*.yml", "*.yaml"], [...tracked, ".github/workflows/ci.yml", "a.yaml"]), [".github/workflows/ci.yml", "a.yaml"]);
  // Not known: a rule with no inputs named, a pattern that is not an extension, no pattern, no file to check.
  assert.deepEqual(perFileReads("eslint", ["*.ts"], [...tracked, "a.ts"]), ["."]);
  assert.deepEqual(perFileReads("constructor", ["*.rs"], tracked), ["."]);
  assert.deepEqual(perFileReads("rustfmt", ["src/**/*.rs"], tracked), ["."]);
  assert.deepEqual(perFileReads("rustfmt", ["*.rs", "build*"], tracked), ["."]);
  assert.deepEqual(perFileReads("rustfmt", ["*.rs.in"], tracked), ["."]);
  assert.deepEqual(perFileReads("rustfmt", [], tracked), ["."]);
  assert.deepEqual(perFileReads("rustfmt", undefined, tracked), ["."]);
  assert.deepEqual(perFileReads("rustfmt", ["*.rs"], ["Cargo.toml", "README.md"]), ["."]);
  assert.deepEqual(Object.keys(PER_FILE_INPUTS).sort(), Object.keys(PER_FILE).sort(), "every per-file rule has its inputs named");
});

test("perFileKeyWord: an input the rule also checks is in the command, by its bytes", () => {
  const tracked = ["Cargo.toml", "crates/a/src/lib.rs", "data/a.json", "package.json", "tools/x.mjs"];
  const withList = [...tracked, ".rightkit/fixture-files.json"];
  const read = (bytes) => (f) => { assert.equal(f, ".rightkit/fixture-files.json"); return bytes; };
  const word = perFileKeyWord("json-parse", ["*.json"], withList, { read: read("one") });
  assert.match(word, /^--inputs=[0-9a-f]{32} $/);
  assert.equal(perFileKeyWord("json-parse", ["*.json"], withList, { read: read("one") }), word);
  assert.notEqual(perFileKeyWord("json-parse", ["*.json"], withList, { read: read("two") }), word);
  const none = { read: () => { throw new Error("no file to read"); } };
  assert.equal(perFileKeyWord("json-parse", ["*.json"], tracked, none), "", "no such list in the commit");
  // For the other rules the list is another file, so it is in the slot's key already.
  for (const [rule, patterns] of Object.entries(PER_FILE)) if (rule !== "json-parse") assert.equal(perFileKeyWord(rule, patterns, [...withList, ".github/a.yml"], none), "", rule);
  assert.equal(perFileKeyWord("eslint", ["*.json"], withList, none), "", "a rule that reads the repository");
  assert.equal(perFileKeyWord("json-parse", ["*.json"], [".rightkit/fixture-files.json"], { read: read("one") }), word, "the list alone is still a file to check");
});

// The gate's plan for a per-file check (RustRight classa.go planChecks): of the files under its reads, the ones a
// pattern takes are checked and every other one is in the key of the slot the passes are kept in.
function fileGate(git, root) {
  const slots = new Map();
  const files = (sha) => git("ls-tree", "-r", sha).split("\n").filter(Boolean).map((l) => { const [meta, name] = l.split("\t"); return [name, meta.split(" ")[2]]; });
  const takes = (name, patterns) => patterns.some((p) => name.slice(name.lastIndexOf("/") + 1).endsWith(p.slice(1)));
  return (sha, reads) => {
    const all = files(sha);
    const out = {};
    for (const [rule, patterns] of Object.entries(PER_FILE)) {
      const tracked = all.map(([f]) => f);
      const check = { id: rule, cmd: `right-release scan ${reads === perFileReads ? perFileKeyWord(rule, patterns, tracked, { root }) : ""}${rule}`, reads: reads(rule, patterns, tracked), files: patterns };
      const inReads = all.filter(([f]) => check.reads.some((r) => under(f, r)));
      const listed = inReads.filter(([f]) => takes(f, check.files));
      const slot = crypto.createHash("sha256").update(JSON.stringify([check.id, check.cmd, inReads.filter(([f]) => !takes(f, check.files))])).digest("hex");
      const done = slots.get(slot) ?? new Set();
      out[rule] = listed.filter(([f, blob]) => !done.has(`${f}\0${blob}`)).map(([f]) => f);
      slots.set(slot, new Set([...done, ...listed.map(([f, blob]) => `${f}\0${blob}`)])); // the run passes
    }
    return out;
  };
}

// The temporary repositories name the toolchain this repository names. cargo runs in them when the step list is
// made, and where rustup is installed another channel would have it fetched.
const TOOLCHAIN = fs.readFileSync(path.join(ROOT, "rust-toolchain.toml"), "utf8");
const CHANNEL = /^channel\s*=\s*"([^"]+)"/m.exec(TOOLCHAIN)[1];

function rustRepo(t) {
  const dir = temp(t, "rk-reads-files-");
  const write = writer(dir);
  write("Cargo.toml", '[workspace]\nmembers = ["crates/a", "crates/b"]\n');
  write("rust-toolchain.toml", TOOLCHAIN);
  for (const name of ["a", "b"]) {
    write(`crates/${name}/Cargo.toml`, `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n`);
    write(`crates/${name}/src/lib.rs`, "pub mod m;\n");
    write(`crates/${name}/src/m.rs`, "pub fn m() {}\n");
  }
  write("package.json", { name: "mini", private: true });
  write("tools/package.json", { name: "tools", type: "module" });
  write("tools/x.mjs", "export {};\n");
  write("tools/y.js", "export {};\n");
  write("data/a.json", { a: 1 });
  write("vendor/upstream-files.json", { files: {} });
  write(".github/workflows/ci.yml", "on: push\n");
  write("README.md", "mini\n");
  const git = (...args) => execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
  git("init", "-q", "-b", "main");
  const commit = (message) => { git("add", "-A"); git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", message); return git("rev-parse", "HEAD"); };
  return { dir, write, git, commit };
}
const RUST = ["crates/a/src/lib.rs", "crates/a/src/m.rs", "crates/b/src/lib.rs", "crates/b/src/m.rs"];
const NONE = { "rustfmt": [], "node-check": [], "json-parse": [], "toml-parse": [], "yaml-parse": [] };

test("a per-file rule runs again on a file that changed, on every file when one of its inputs changed, and not at all for another change", (t) => {
  const { dir, write, git, commit } = rustRepo(t);
  const gate = fileGate(git, dir);
  const run = (file, text, message = file) => { if (file) write(file, text); return gate(commit(message), perFileReads); };
  assert.deepEqual(run(null, null, "one"), {
    "rustfmt": RUST,
    "node-check": ["tools/x.mjs", "tools/y.js"],
    "json-parse": ["data/a.json", "package.json", "tools/package.json", "vendor/upstream-files.json"],
    "toml-parse": ["Cargo.toml", "crates/a/Cargo.toml", "crates/b/Cargo.toml", "rust-toolchain.toml"],
    "yaml-parse": [".github/workflows/ci.yml"],
  }, "the first run checks every file");
  assert.deepEqual(run("README.md", "mini, changed\n"), NONE, "prose is no rule's file and no rule's input");
  assert.deepEqual(run("docs/new/notes.md", "notes\n"), NONE);
  assert.deepEqual(run("crates/a/src/m.rs", "pub fn m() -> u8 { 1 }\n"), { ...NONE, "rustfmt": ["crates/a/src/m.rs"] }, "one Rust file");
  assert.deepEqual(run("crates/b/src/new.rs", "pub fn n() {}\n"), { ...NONE, "rustfmt": ["crates/b/src/new.rs"] }, "a new Rust file");
  const rust = [...RUST, "crates/b/src/new.rs"].sort();
  assert.deepEqual(run("crates/a/Cargo.toml", '[package]\nname = "a"\nversion = "0.1.0"\nedition = "2024"\n'), { ...NONE, "rustfmt": rust, "toml-parse": ["crates/a/Cargo.toml"] }, "a manifest holds the edition");
  assert.deepEqual(run("crates/b/rustfmt.toml", "max_width = 120\n"), { ...NONE, "rustfmt": rust, "toml-parse": ["crates/b/rustfmt.toml"] }, "a formatter configuration that is new");
  assert.deepEqual(run("crates/b/.rustfmt.toml", "max_width = 100\n"), { ...NONE, "rustfmt": rust, "toml-parse": ["crates/b/.rustfmt.toml"] });
  assert.deepEqual(run("rust-toolchain.toml", `${TOOLCHAIN}# changed\n`), { ...NONE, "rustfmt": rust, "toml-parse": ["rust-toolchain.toml"] }, "the toolchain the formatter comes from");
  assert.deepEqual(run("crates/a/rust-toolchain", `${CHANNEL}\n`), { ...NONE, "rustfmt": rust }, "the toolchain file without an extension");
  assert.deepEqual(run("vendor/upstream-files.json", '{ "files": { "vendor/x.rs": "00" } }\n'), { ...NONE, "rustfmt": rust, "json-parse": ["vendor/upstream-files.json"] }, "which vendored files are left as they are");
  assert.deepEqual(run("tools/x.mjs", "export const x = 1;\n"), { ...NONE, "node-check": ["tools/x.mjs"] }, "one script");
  assert.deepEqual(run("tools/package.json", '{ "name": "tools", "type": "commonjs" }\n'), { ...NONE, "node-check": ["tools/x.mjs", "tools/y.js"], "json-parse": ["tools/package.json"] }, "a package.json says whether a .js file is a module");
  assert.deepEqual(run("data/a.json", '{ "a": 2 }\n'), { ...NONE, "json-parse": ["data/a.json"] });
  assert.deepEqual(run(".github/workflows/ci.yml", "on: pull_request\n"), { ...NONE, "yaml-parse": [".github/workflows/ci.yml"] });
  // The files declared malformed on purpose decide what three of the rules leave out.
  const all = run(".rightkit/fixture-files.json", '{ "schema": 1, "files": {} }\n');
  assert.deepEqual([all["rustfmt"], all["node-check"], all["toml-parse"].length, all["yaml-parse"]], [rust, ["tools/x.mjs", "tools/y.js"], 6, []]);
  // json-parse checks that file itself, so the gate cannot key on it as another file: its bytes are in the command.
  assert.deepEqual(all["json-parse"], [".rightkit/fixture-files.json", "data/a.json", "package.json", "tools/package.json", "vendor/upstream-files.json"]);
  const taken = run(".rightkit/fixture-files.json", '{ "schema": 1, "files": { } }\n', "a file taken off the list");
  assert.equal(taken["json-parse"].length, 5, "a file taken off the list is checked again");
  assert.deepEqual([taken["rustfmt"], taken["node-check"]], [rust, ["tools/x.mjs", "tools/y.js"]]);
  // Back to a state already checked: nothing runs.
  assert.deepEqual(run("README.md", "mini\n"), NONE);
  // The step list carries the same reads and the same word.
  const tracked = trackedFiles(dir);
  const { list } = generateSteps(dir, { host: "linux", runner: "right-release" });
  const json = list.checks.find((c) => c.id === "json-parse");
  assert.match(json.cmd, /^right-release scan --inputs=[0-9a-f]{32} json-parse$/);
  assert.equal(json.cmd, `right-release scan ${perFileKeyWord("json-parse", PER_FILE["json-parse"], tracked, { root: dir })}json-parse`);
  const node = list.checks.find((c) => c.id === "node-check");
  assert.deepEqual([node.cmd, node.reads, node.files], ["right-release scan node-check", perFileReads("node-check", PER_FILE["node-check"], tracked), PER_FILE["node-check"]]);
  assert.deepEqual(json.reads, perFileReads("json-parse", PER_FILE["json-parse"], tracked));
});

test("checkerLock: the nearest pnpm-lock.yaml above the checker's folder, and none when the checker is not in the repository", { skip: process.platform === "win32" ? "makes a link" : false }, (t) => {
  const root = temp(t, "rk-reads-lock-");
  const tracked = ["pnpm-lock.yaml", "apps/x/pnpm-lock.yaml", "apps/x/package.json", "packages/release/package.json", "a.toml"];
  const at = (...parts) => path.join(root, ...parts);
  assert.equal(checkerLock(tracked, root, at("packages", "release")), "pnpm-lock.yaml");
  assert.equal(checkerLock(tracked, root, at("apps", "x", "node_modules", ".pnpm", "r", "node_modules", "@rightkit", "release")), "apps/x/pnpm-lock.yaml", "the install the checker is in");
  assert.equal(checkerLock(tracked, root, at("apps", "x")), "apps/x/pnpm-lock.yaml", "a lockfile in the checker's own folder");
  assert.equal(checkerLock(tracked, root, at("apps", "xy", "release")), "pnpm-lock.yaml", "apps/xy is not apps/x");
  assert.equal(checkerLock(tracked, root, root), "pnpm-lock.yaml", "the checker is the repository itself");
  assert.equal(checkerLock(tracked, root, at("..tools", "release")), "pnpm-lock.yaml", "a folder whose name starts with two dots is in the repository");
  assert.equal(checkerLock(tracked.slice(1), root, at("packages", "release")), null, "no lockfile above it");
  assert.equal(checkerLock(tracked, root, path.dirname(root)), null, "the checker is above the repository");
  assert.equal(checkerLock(tracked, root, path.join(path.dirname(root), "elsewhere", "release")), null, "the checker is beside the repository");
  assert.equal(checkerLock(tracked, undefined, at("packages", "release")), null, "no repository given");
  // A repository reached through a link is the same repository, for a folder that exists and for one that does not.
  const other = temp(t, "rk-reads-lock-link-");
  fs.symlinkSync(root, path.join(other, "repo"));
  fs.mkdirSync(at("packages", "release"), { recursive: true });
  assert.equal(checkerLock(tracked, path.join(other, "repo"), at("packages", "release")), "pnpm-lock.yaml");
  assert.equal(checkerLock(tracked, root, path.join(other, "repo", "packages", "release")), "pnpm-lock.yaml");
  assert.equal(checkerLock(tracked, path.join(other, "repo"), at("apps", "x", "not", "there")), "apps/x/pnpm-lock.yaml");
  assert.equal(checkerLock(tracked, root, path.join(other, "repo", "apps", "x", "not", "there")), "apps/x/pnpm-lock.yaml");
  // This repository: the checker is packages/release, and the root lockfile pins its install.
  assert.equal(checkerLock(trackedFiles(ROOT), ROOT), "pnpm-lock.yaml");
});

test("toml-parse reads the lockfile that pins its parser, and a change to that lockfile runs it on every file again", (t) => {
  const { dir, write, git, commit } = rustRepo(t);
  write("pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
  write("tools/pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
  const tracked = ["pnpm-lock.yaml", "tools/pnpm-lock.yaml", "Cargo.toml", "crates/a/Cargo.toml", "crates/a/src/lib.rs", "package.json", "tools/x.mjs", "data/a.json"];
  const inRepo = { root: dir, checkerDir: path.join(dir, "packages", "release") };
  assert.deepEqual(perFileReads("toml-parse", PER_FILE["toml-parse"], tracked, inRepo), ["Cargo.toml", "crates/a/Cargo.toml", "pnpm-lock.yaml"]);
  assert.deepEqual(perFileReads("toml-parse", PER_FILE["toml-parse"], tracked, { root: dir, checkerDir: path.join(dir, "tools", "node_modules", "@rightkit", "release") }), ["Cargo.toml", "crates/a/Cargo.toml", "tools/pnpm-lock.yaml"], "the lockfile of the install the checker is in, and not the other");
  assert.deepEqual(perFileReads("toml-parse", PER_FILE["toml-parse"], tracked, { root: dir, checkerDir: path.join(path.dirname(dir), "release") }), ["Cargo.toml", "crates/a/Cargo.toml"], "a checker outside the repository: no file of the commit pins its install");
  assert.deepEqual(perFileReads("toml-parse", PER_FILE["toml-parse"], tracked), ["Cargo.toml", "crates/a/Cargo.toml"], "without the repository's folder the lockfile is not known");
  for (const rule of ["rustfmt", "node-check", "json-parse"]) assert.deepEqual(perFileReads(rule, PER_FILE[rule], tracked, inRepo).filter((f) => f.endsWith("pnpm-lock.yaml")), [], `${rule} loads nothing from the install`);
  assert.equal(perFileKeyWord("toml-parse", PER_FILE["toml-parse"], tracked, { ...inRepo, read: () => { throw new Error("no input of toml-parse is a file it checks"); } }), "");
  // Through the gate's plan: the checker in the repository, then outside it.
  const toml = ["Cargo.toml", "crates/a/Cargo.toml", "crates/b/Cargo.toml", "rust-toolchain.toml"];
  const pinned = (rule, patterns, files) => perFileReads(rule, patterns, files, inRepo);
  const gate = fileGate(git, dir);
  assert.deepEqual(gate(commit("one"), pinned)["toml-parse"], toml);
  write("README.md", "mini, changed\n");
  assert.deepEqual(gate(commit("prose"), pinned), NONE);
  write("pnpm-lock.yaml", "lockfileVersion: '9.0'\n# another parser\n");
  assert.deepEqual(gate(commit("the install"), pinned), { ...NONE, "toml-parse": toml, "yaml-parse": ["pnpm-lock.yaml"] }, "every TOML file again; yaml-parse checks the lockfile as one of its own files");
  write("tools/pnpm-lock.yaml", "lockfileVersion: '9.0'\n# not the checker's\n");
  assert.deepEqual(gate(commit("another install"), pinned), { ...NONE, "yaml-parse": ["tools/pnpm-lock.yaml"] });
  const outside = fileGate(git, dir);
  outside(git("rev-parse", "HEAD"), perFileReads);
  write("pnpm-lock.yaml", "lockfileVersion: '9.0'\n");
  assert.deepEqual(outside(commit("the install, for a checker that is not in it"), perFileReads), { ...NONE, "yaml-parse": ["pnpm-lock.yaml"] });
});

test("with `.` as its reads a per-file rule ran on every file after any change that was not its own", (t) => {
  const { dir, write, git, commit } = rustRepo(t);
  const gate = fileGate(git, dir);
  const whole = () => ["."];
  gate(commit("one"), whole);
  write("README.md", "mini, changed\n");
  const after = gate(commit("prose"), whole);
  assert.deepEqual(after["rustfmt"], RUST);
  assert.deepEqual(after["node-check"], ["tools/x.mjs", "tools/y.js"]);
  assert.equal(after["json-parse"].length, 4);
});

test("on this repository each per-file rule reads its files and its inputs, and no other file", () => {
  const list = repositoryPlan().gate;
  const tracked = trackedFiles(ROOT);
  const name = (f) => f.slice(f.lastIndexOf("/") + 1);
  const nearest = (f, file) => { for (let d = path.posix.dirname(f); ; d = path.posix.dirname(d)) { const at = d === "." ? file : `${d}/${file}`; if (tracked.includes(at)) return at; if (d === ".") return null; } };
  const known = new Set(tracked);
  for (const [rule, patterns] of Object.entries(PER_FILE)) {
    const check = list.checks.find((c) => c.id === rule);
    if (!check) continue; // a rule whose tool is not on this machine is not in the list (generateSteps notes it)
    assert.deepEqual(check.files, patterns);
    assert.deepEqual(check.reads, perFileReads(rule, patterns, tracked, { root: ROOT }), rule);
    assert.equal(check.cmd, `${RUNNER} scan ${perFileKeyWord(rule, patterns, tracked, { root: ROOT })}${rule}`);
    assert.equal(check.reads.includes("."), false, `${rule} does not read the repository`);
    for (const f of check.reads) assert.ok(known.has(f), `${rule} reads ${f}, a file of the commit`);
  }
  const reads = (rule) => new Set(perFileReads(rule, PER_FILE[rule], tracked, { root: ROOT }));
  // Counted here from the tracked files, not from the code under test.
  const rustfmt = reads("rustfmt");
  const rs = tracked.filter((f) => f.endsWith(".rs"));
  assert.ok(rs.length > 1000, `${rs.length} Rust files`);
  const manifests = new Set(rs.map((f) => nearest(f, "Cargo.toml")).filter(Boolean));
  assert.ok(manifests.size > 100, `${manifests.size} manifests above Rust files`);
  for (const f of [...rs, ...manifests, ...tracked.filter((f) => /^\.?rustfmt\.toml$|^rust-toolchain(\.toml)?$/.test(name(f)))]) assert.ok(rustfmt.has(f), `rustfmt reads ${f}`);
  assert.ok(rustfmt.has("rust-toolchain.toml") && rustfmt.has("crates/rightkit-asr/rustfmt.toml") && rustfmt.has("Cargo.toml") && rustfmt.has("vendor/upstream-files.json"));
  const node = reads("node-check");
  const scripts = tracked.filter((f) => /\.(mjs|js|cjs)$/.test(f));
  for (const f of [...scripts, ...new Set(scripts.map((s) => nearest(s, "package.json")).filter(Boolean))]) assert.ok(node.has(f), `node-check reads ${f}`);
  for (const f of ["README.md", "packages/release/CHANGELOG.md", "docs/CI.md", "packages/onboarding/src/index.ts", ".github/workflows/ci.yml"]) {
    for (const rule of ["rustfmt", "node-check", "json-parse", "toml-parse"]) assert.equal(reads(rule).has(f), false, `a change to ${f} does not run ${rule} again`);
  }
  assert.equal(node.has("crates/rightkit-agent/src/lib.rs") || node.has("Cargo.toml"), false);
  // The TOML parser comes from the checker's install, which the root lockfile pins; no other rule loads from it.
  assert.ok(reads("toml-parse").has("pnpm-lock.yaml"));
  assert.deepEqual([...reads("toml-parse")].filter((f) => !f.endsWith(".toml")), ["pnpm-lock.yaml"]);
  for (const rule of ["rustfmt", "node-check", "json-parse"]) assert.equal(reads(rule).has("pnpm-lock.yaml"), false, rule);
  assert.equal(rustfmt.has("package.json") || rustfmt.has("packages/release/gate/scan-steps.mjs"), false);
});

// ---- cargo-package-list:<crate> ----

const toml = loadTomlParse();
const crateToml = (name, more = "") => `[package]\nname = "${name}"\nversion = "0.1.0"\nedition = "2021"\n${more}`;
// A workspace in memory: a and b are members, a depends on b by path, p is a member that is never published,
// x is left out of the workspace, and v is outside the members and comes in by a patch.
const MINI = Object.freeze({
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nexclude = ["crates/x"]\nresolver = "2"\n\n[patch.crates-io]\nv = { path = "vendor/v" }\n',
  "Cargo.lock": "version = 4\n",
  "rust-toolchain.toml": TOOLCHAIN,
  ".gitignore": "target\n",
  ".cargo/config.toml": "[net]\noffline = true\n",
  "crates/a/Cargo.toml": crateToml("a", '\n[dependencies]\nb = { path = "../b", version = "0.1.0" }\n'),
  "crates/a/src/lib.rs": "",
  "crates/b/Cargo.toml": crateToml("b"),
  "crates/b/src/lib.rs": "",
  "crates/p/Cargo.toml": crateToml("p", "publish = false\n"),
  "crates/p/src/lib.rs": "",
  "crates/x/Cargo.toml": crateToml("x"),
  "crates/x/src/lib.rs": "",
  "vendor/v/Cargo.toml": crateToml("v"),
  "vendor/v/src/lib.rs": "",
  "README.md": "mini\n",
});
const cargoOf = (files, ws = ".") => cargoWorkspace(ws, Object.keys(files), { read: (f) => files[f], parse: toml });
const listRow = (name, cwd = ".") => ({ id: `cargo-package-list:${name}`, tool: "cargo", cwd, args: ["package", "-p", name, "--list", "--allow-dirty", "--locked"] });
const cargoReads = (files, row, isLink = () => false) => cargoPackageReads(row, { tracked: Object.keys(files), workspace: (dir) => cargoOf(files, dir), isLink });
const MINI_MANIFESTS = ["Cargo.toml", "crates/a/Cargo.toml", "crates/b/Cargo.toml", "crates/p/Cargo.toml", "vendor/v/Cargo.toml"];

test("cargoWorkspace: the manifests cargo loads are the workspace's, its members' and every path dependency's", () => {
  const ws = cargoOf(MINI);
  assert.deepEqual(ws.manifests, MINI_MANIFESTS, "x is excluded; v comes in by the patch");
  assert.deepEqual([...ws.crates].map(([name, c]) => [name, c.dir]).sort(), [["a", "crates/a"], ["b", "crates/b"], ["p", "crates/p"], ["v", "vendor/v"]]);
  // Each table that can hold a path leads to that crate's manifest, and that crate's own paths are followed.
  const far = { "far/w/Cargo.toml": crateToml("w", '\n[dependencies]\nz = { path = "../z" }\n'), "far/z/Cargo.toml": crateToml("z") };
  const tables = {
    "[dependencies]": '\n[dependencies]\nw = { path = "../../far/w" }\n',
    "[dev-dependencies]": '\n[dev-dependencies]\nw = { path = "../../far/w" }\n',
    "[build-dependencies]": '\n[build-dependencies]\nw = { path = "../../far/w" }\n',
    "a target's table": '\n[target.\'cfg(unix)\'.dependencies]\nw = { path = "../../far/w" }\n',
    "a dotted key": '\n[dependencies.w]\npath = "../../far/w"\n',
  };
  for (const [what, text] of Object.entries(tables)) {
    const found = cargoOf({ ...MINI, ...far, "crates/b/Cargo.toml": crateToml("b", text) });
    assert.deepEqual(found.manifests.filter((f) => f.startsWith("far/")), ["far/w/Cargo.toml", "far/z/Cargo.toml"], what);
  }
  const rootTables = { "[workspace.dependencies]": '\n[workspace.dependencies]\nw = { path = "far/w" }\n', "[replace]": '\n[replace]\n"w:0.1.0" = { path = "far/w" }\n', "a second patch": '\n[patch."https://example.invalid/w"]\nw = { path = "far/w" }\n' };
  for (const [what, text] of Object.entries(rootTables)) {
    const found = cargoOf({ ...MINI, ...far, "Cargo.toml": MINI["Cargo.toml"] + text });
    assert.deepEqual(found.manifests.filter((f) => f.startsWith("far/")), ["far/w/Cargo.toml", "far/z/Cargo.toml"], what);
  }
  // A path with no manifest in the commit adds nothing, and a dependency without a path is not a place.
  assert.deepEqual(cargoOf({ ...MINI, "crates/b/Cargo.toml": crateToml("b", '\n[dependencies]\nserde = "1"\ngone = { path = "../gone" }\n') }).manifests, MINI_MANIFESTS);
  // Members named one by one, a member in a deeper folder, and a folder under an excluded one.
  const named = cargoOf({ ...MINI, "Cargo.toml": '[workspace]\nmembers = ["crates/a", "crates/b", "tools/*/core"]\nexclude = ["tools/old"]\n', "tools/t/core/Cargo.toml": crateToml("t"), "tools/old/core/Cargo.toml": crateToml("old"), "tools/t/Cargo.toml": crateToml("not-a-member"), "tools/u/v/core/Cargo.toml": crateToml("too-deep"), "tools/t/core/fuzz/Cargo.toml": crateToml("inside-a-member"), "elsewhere/crates/a/Cargo.toml": crateToml("same-end") });
  assert.deepEqual(named.manifests, ["Cargo.toml", "crates/a/Cargo.toml", "crates/b/Cargo.toml", "tools/t/core/Cargo.toml"]);
  // A name that only looks like a pattern's is not a member: `.` in a name is not any character.
  assert.deepEqual(cargoOf({ ...MINI, "Cargo.toml": '[workspace]\nmembers = ["cr.tes/*"]\n' }).manifests, ["Cargo.toml"]);
});

test("cargoWorkspace: what cannot be shown is not guessed", () => {
  const without = ({ [Object.keys(MINI)[0]]: _, ...rest }) => rest;
  assert.equal(cargoOf(without(MINI)), null, "no manifest in the folder");
  assert.equal(cargoOf({ ...MINI, "Cargo.toml": crateToml("alone") }), null, "a manifest with no [workspace]: cargo looks in the folders above");
  assert.equal(cargoOf({ ...MINI, "Cargo.toml": 'workspace = "elsewhere"\n' }), null, "workspace is not a table");
  for (const pattern of ["crates/**", "crates/?", "crates/[ab]", "crates/{a,b}", "!crates/a"]) {
    assert.equal(cargoOf({ ...MINI, "Cargo.toml": `[workspace]\nmembers = ["${pattern}"]\n` }), null, pattern);
  }
  for (const outside of ["../other", "/abs/crate", "crates/../../other", "..", "C:/abs/crate", "C:\\\\abs\\\\crate"]) {
    assert.equal(cargoOf({ ...MINI, "Cargo.toml": `[workspace]\nmembers = ["crates/*", "${outside}"]\n` }), null, `a member at ${outside}`);
    assert.equal(cargoOf({ ...MINI, "crates/b/Cargo.toml": crateToml("b", `\n[dependencies]\nw = { path = "${/^(\/|[A-Z]:)/.test(outside) ? outside : `../../${outside}`}" }\n`) }), null, `a path dependency at ${outside}`);
  }
  assert.equal(cargoOf({ ...MINI, "crates/b/Cargo.toml": "[package\n" }), null, "a member's manifest that cannot be read");
  assert.equal(cargoOf({ ...MINI, "vendor/v/Cargo.toml": "= =\n" }), null, "a path dependency's manifest that cannot be read");
  // A .cargo/config in the workspace's folder or above it that names crates by path: cargo loads other manifests.
  const config = (text, file = ".cargo/config.toml", ws = ".") => cargoOf({ ...MINI, "sub/Cargo.toml": MINI["Cargo.toml"], "sub/vendor/v/Cargo.toml": crateToml("v"), [file]: text }, ws);
  assert.equal(config('paths = ["vendor/v"]\n'), null, "paths");
  assert.equal(config('[patch.crates-io]\nv = { path = "vendor/v" }\n'), null, "[patch]");
  assert.equal(config('paths = ["vendor/v"]\n', ".cargo/config"), null, "the old name of the file");
  assert.equal(config("[net\n"), null, "a config that cannot be read");
  assert.equal(config('paths = ["vendor/v"]\n', ".cargo/config.toml", "sub"), null, "a config above the workspace's folder");
  assert.equal(config('paths = ["vendor/v"]\n', "sub/.cargo/config.toml", "sub"), null, "a config in a workspace that is in a folder");
  const deep = { ...MINI, "sub/deep/Cargo.toml": MINI["Cargo.toml"] };
  assert.notEqual(cargoOf(deep, "sub/deep"), null);
  assert.equal(cargoOf({ ...deep, "sub/.cargo/config.toml": 'paths = ["vendor/v"]\n' }, "sub/deep"), null, "a config between the workspace's folder and the root");
  assert.notEqual(config('[net]\noffline = true\n\n[alias]\nb = "build"\n\n[build]\njobs = 2\n'), null, "a config that names no crate");
  assert.notEqual(config('paths = ["vendor/v"]\n', "sub/.cargo/config.toml"), null, "a config in a folder cargo does not pass on its way up");
  assert.notEqual(config('paths = ["vendor/v"]\n', "crates/a/.cargo/config.toml"), null, "a config below the workspace's folder");
  assert.notEqual(config('paths = ["vendor/v"]\n', ".cargo/audit.toml"), null, "another file of .cargo");
  // An excluded folder outside the repository takes nothing away and is no reason to give up.
  assert.deepEqual(cargoOf({ ...MINI, "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\nexclude = ["../elsewhere", "crates/x"]\n' }).manifests, MINI_MANIFESTS.filter((f) => !f.startsWith("vendor/")));
  // Two crates of one name: neither is known by that name.
  const twice = cargoOf({ ...MINI, "vendor/v/Cargo.toml": crateToml("b") });
  assert.equal(twice.crates.get("b"), null);
  assert.equal(twice.crates.get("a").dir, "crates/a");
});

test("cargoWorkspace: the layout word changes with the name of any file in the workspace's crates, and with nothing else", () => {
  const word = (files) => cargoOf(files).layout;
  const base = word(MINI);
  assert.match(base, /^[0-9a-f]{32}$/);
  const plus = (f) => word({ ...MINI, [f]: "" });
  const minus = (f) => { const { [f]: _, ...rest } = MINI; return word(rest); };
  for (const f of ["crates/b/src/bin/tool.rs", "crates/b/build.rs", "crates/p/tests/t.rs", "vendor/v/examples/e.rs", "crates/x/src/more.rs", "crates/q/notes.txt", "crates/README.md"]) assert.notEqual(plus(f), base, `a new file ${f}`);
  for (const f of ["crates/b/src/lib.rs", "crates/p/src/lib.rs", "vendor/v/src/lib.rs"]) assert.notEqual(minus(f), base, `${f} taken away`);
  const { "crates/b/src/lib.rs": moved, ...rest } = MINI;
  assert.notEqual(word({ ...rest, "crates/b/src/main.rs": moved }), base, "a file renamed");
  for (const f of ["docs/notes.md", "packages/a/src/index.ts", "vendor/other/file.rs", "cratesx/a/src/lib.rs", "elsewhere/crates/b/src/lib.rs", ".cargo/extra.toml"]) assert.equal(plus(f), base, `${f} is in no crate of the workspace`);
  // The order the files are listed in is not in the word.
  assert.equal(cargoWorkspace(".", Object.keys(MINI).reverse(), { read: (f) => MINI[f], parse: toml }).layout, base);
  // What is in a file is not in the word: the row of the crate that holds the file reads it.
  assert.equal(word({ ...MINI, "crates/b/src/lib.rs": "pub fn changed() {}\n", "README.md": "changed\n" }), base);
  // Two sets of names that differ only in where one name ends and the next begins are two words.
  assert.notEqual(word({ ...MINI, "crates/b/k": "", "crates/b/l": "" }), word({ ...MINI, "crates/b/kcrates/b/l": "" }));
  // A workspace that takes the repository's root as a member: every file is in a crate.
  const rooted = (files) => cargoOf({ ...files, "Cargo.toml": `${crateToml("root")}\n[workspace]\nmembers = [".", "crates/*"]\n` }).layout;
  assert.notEqual(rooted({ ...MINI, "docs/notes.md": "" }), rooted(MINI));
  const rootedBare = (files) => cargoOf({ ...files, "Cargo.toml": '[workspace]\nmembers = [".", "crates/*"]\n' }).layout;
  assert.notEqual(rootedBare({ ...MINI, "docs/notes.md": "" }), rootedBare(MINI), "and when the root's manifest names no crate");
});

test("cargoPackageReads: the crate's folder, every manifest of the workspace, the lockfile, the settings above, and the files the manifest names outside", () => {
  const common = [".cargo", ".gitignore", "Cargo.lock", "Cargo.toml"];
  const others = ["rust-toolchain.toml", "vendor/v/Cargo.toml"];
  assert.deepEqual(cargoReads(MINI, listRow("a")), [...common, "crates/a", "crates/b/Cargo.toml", "crates/p/Cargo.toml", ...others]);
  assert.deepEqual(cargoReads(MINI, listRow("b")), [...common, "crates/a/Cargo.toml", "crates/b", "crates/p/Cargo.toml", ...others]);
  assert.deepEqual(cargoReads(MINI, { ...listRow("b"), args: ["package", "--package", "b", "--list"] }), cargoReads(MINI, listRow("b")), "--package is -p");
  // Files the manifest names outside the crate's folder are read; those inside are in the folder already.
  const named = (more, extra = {}) => cargoReads({ ...MINI, ...extra, "crates/b/Cargo.toml": crateToml("b", more) }, listRow("b")).filter((f) => !cargoReads(MINI, listRow("b")).includes(f));
  assert.deepEqual(named('readme = "../../README.md"\nlicense-file = "../../LICENSE"\nbuild = "../build-all.rs"\n'), ["LICENSE", "README.md", "crates/build-all.rs"]);
  assert.deepEqual(named('readme = "docs/README.md"\nbuild = "build.rs"\n'), []);
  assert.deepEqual(named('\n[lib]\npath = "../shared/lib.rs"\n\n[[bin]]\nname = "t"\npath = "../shared/bin.rs"\n\n[[example]]\nname = "e"\npath = "../shared/e.rs"\n\n[[test]]\nname = "u"\npath = "../shared/u.rs"\n\n[[bench]]\nname = "n"\npath = "../shared/n.rs"\n'), ["crates/shared/bin.rs", "crates/shared/e.rs", "crates/shared/lib.rs", "crates/shared/n.rs", "crates/shared/u.rs"]);
  // A readme or a licence taken from the workspace is the file the workspace names, from the workspace's folder.
  const inherited = { ...MINI, "Cargo.toml": `${MINI["Cargo.toml"]}\n[workspace.package]\nreadme = "docs/crate.md"\nlicense-file = "LICENSE"\n`, "crates/b/Cargo.toml": crateToml("b", "readme.workspace = true\nlicense-file.workspace = true\n") };
  assert.deepEqual(cargoReads(inherited, listRow("b")).filter((f) => !cargoReads(MINI, listRow("b")).includes(f)), ["LICENSE", "docs/crate.md"]);
  assert.deepEqual(named("readme.workspace = true\n"), [], "the workspace names none");
  assert.deepEqual(cargoReads({ ...inherited, "crates/b/Cargo.toml": crateToml("b") }, listRow("b")), cargoReads(MINI, listRow("b")), "the workspace names them and the crate does not take them");
  assert.deepEqual(named('readme = "../../README.md"\nlicense-file = "../../README.md"\n'), ["README.md"], "a file named twice is read once");
  assert.deepEqual(named("readme = false\n"), [], "no readme is no file");
  // The .gitignore files above the crate, and no other crate's.
  const ignores = cargoReads({ ...MINI, "crates/.gitignore": "*.tmp\n", "crates/a/.gitignore": "x\n", "docs/.gitignore": "y\n" }, listRow("b"));
  assert.ok(ignores.includes("crates/.gitignore") && ignores.includes(".gitignore"));
  assert.equal(ignores.includes("crates/a/.gitignore") || ignores.includes("docs/.gitignore"), false);
  // The old name of the toolchain file, and no toolchain file at all.
  const { "rust-toolchain.toml": _toolchain, ".cargo/config.toml": _config, "Cargo.lock": _lock, ...bare } = MINI;
  assert.ok(cargoReads({ ...bare, "rust-toolchain": `${CHANNEL}\n` }, listRow("b")).includes("rust-toolchain"));
  assert.deepEqual(cargoReads(bare, listRow("b")), [".gitignore", "Cargo.toml", "crates/a/Cargo.toml", "crates/b", "crates/p/Cargo.toml", "vendor/v/Cargo.toml"], "what is not in the commit is not named");
  // A workspace in a folder of the repository: its lockfile, and the settings in its folder and above it.
  const deep = Object.fromEntries(Object.entries(MINI).map(([f, text]) => [f === "README.md" || f === ".gitignore" ? f : `sub/${f}`, text]));
  const fromSub = cargoReads({ ...deep, ".cargo/config.toml": "", "rust-toolchain.toml": "", "sub/crates/.cargo/config.toml": "", "other/.cargo/config.toml": "" }, listRow("b", "sub"));
  assert.deepEqual(fromSub, [".cargo", ".gitignore", "rust-toolchain.toml", "sub/.cargo", "sub/Cargo.lock", "sub/Cargo.toml", "sub/crates/a/Cargo.toml", "sub/crates/b", "sub/crates/p/Cargo.toml", "sub/rust-toolchain.toml", "sub/vendor/v/Cargo.toml"]);
  assert.deepEqual(cargoReads(deep, listRow("b", "sub/")), cargoReads(deep, listRow("b", "sub")), "the row's folder with a slash at its end");
  assert.deepEqual(cargoReads(deep, listRow("b", "sub\\")), cargoReads(deep, listRow("b", "sub")), "or written the Windows way");
});

test("cargoPackageReads: `.` when what the row reads cannot be shown", () => {
  const whole = (files, row, why, isLink) => assert.deepEqual(cargoReads(files, row, isLink), ["."], why);
  whole(MINI, { ...listRow("b"), args: ["package", "--list"] }, "the row names no crate");
  whole(MINI, { ...listRow("b"), args: ["package", "-p", "a", "-p", "b", "--list"] }, "the row names two");
  whole(MINI, { ...listRow("b"), args: undefined }, "the row has no words");
  whole(MINI, listRow("nobody"), "a crate the workspace does not hold");
  whole(MINI, listRow("x"), "a crate left out of the workspace");
  whole(MINI, listRow("b", "crates"), "a row that runs where no workspace is");
  whole({ ...MINI, "Cargo.toml": '[workspace]\nmembers = ["crates/**"]\n' }, listRow("b"), "a workspace that cannot be read");
  whole({ ...MINI, "vendor/v/Cargo.toml": crateToml("b") }, listRow("b"), "two crates of the name");
  whole({ ...MINI, ".cargo/config.toml": 'paths = ["vendor/v"]\n' }, listRow("b"), "a .cargo config that names crates by path");
  whole({ ...MINI, ".cargo/config.toml": '[patch.crates-io]\nv = { path = "vendor/v" }\n' }, listRow("b"), "or patches one");
  whole({ ...MINI, "Cargo.toml": `${crateToml("root")}\n[workspace]\nmembers = ["crates/*"]\n` }, listRow("root"), "the crate is the repository's root");
  const b = (more) => ({ ...MINI, "crates/b/Cargo.toml": crateToml("b", more) });
  whole(b('readme = "../../../README.md"\n'), listRow("b"), "a readme outside the repository");
  whole(b('license-file = "/etc/LICENSE"\n'), listRow("b"), "a licence at a fixed place on the machine");
  whole(b('license-file = "C:/LICENSE"\n'), listRow("b"), "or on a Windows drive");
  whole(b('build = "../../../build.rs"\n'), listRow("b"), "a build script outside the repository");
  whole(b('\n[[bin]]\nname = "t"\npath = "../../../t.rs"\n'), listRow("b"), "a target outside the repository");
  whole(b('include = ["src/**", "../shared/**"]\n'), listRow("b"), "an include pattern that climbs out");
  whole(b('exclude = ["..\\\\shared"]\n'), listRow("b"), "an exclude pattern that climbs out, written the Windows way");
  whole({ ...MINI, "Cargo.toml": `${MINI["Cargo.toml"]}\n[workspace.package]\nreadme = "../README.md"\n`, "crates/b/Cargo.toml": crateToml("b", "readme.workspace = true\n") }, listRow("b"), "the workspace's readme is outside the repository");
  whole({ ...MINI, "crates/b/assets/link": "" }, listRow("b"), "a link in the crate: cargo lists what it points at", (f) => f === "crates/b/assets/link");
  // A link in another crate is that crate's row's, and a pattern that stays inside is fine.
  assert.notDeepEqual(cargoReads({ ...MINI, "crates/a/link": "" }, listRow("b"), (f) => f === "crates/a/link"), ["."]);
  assert.notDeepEqual(cargoReads(b('include = ["src/**", "docs/a..b.md"]\nexclude = ["src/x"]\n'), listRow("b")), ["."]);
});

test("cargoLayoutWord: a narrowed row carries its workspace's word; a row that reads the repository carries none", () => {
  const workspace = (dir) => cargoOf(MINI, dir);
  assert.equal(cargoLayoutWord(listRow("b"), ["crates/b"], workspace), `--inputs=${cargoOf(MINI).layout} `);
  assert.equal(cargoLayoutWord(listRow("b"), ["."], workspace), "");
  assert.equal(cargoLayoutWord(listRow("b", "nowhere"), ["."], workspace), "", "and its workspace is not asked for");
  // The word is that of the workspace the row runs in.
  const sub = Object.fromEntries(Object.entries(MINI).map(([f, text]) => [`sub/${f}`, text]));
  assert.equal(cargoLayoutWord(listRow("b", "sub"), ["sub/crates/b"], (dir) => cargoOf(sub, dir)), `--inputs=${cargoOf(sub, "sub").layout} `);
});

// cargo is run where the step list of a Cargo workspace is made, and by the test of cargo itself.
// The real cargo runs on hosted CI, or locally only with the real-host switch: not even its version is asked otherwise.
const mayRunCargo = process.env.CI === "true" || realHost;
const haveCargo = mayRunCargo && (() => { try { execFileSync("cargo", ["--version"], { cwd: ROOT, stdio: "ignore" }); return true; } catch { return false; } })();
const NO_CARGO = mayRunCargo ? "cargo is not on this machine" : needsRealHost("runs the real cargo");

function cargoRepo(t) {
  const dir = temp(t, "rk-reads-cargo-");
  const write = writer(dir);
  for (const [f, text] of Object.entries(MINI)) write(f, text);
  const git = (...args) => execFileSync("git", args, { cwd: dir, encoding: "utf8" }).trim();
  git("init", "-q", "-b", "main");
  const commit = (message) => { git("add", "-A"); git("-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", message); return git("rev-parse", "HEAD"); };
  // The gate's key for a whole check, as in workspace() above.
  const object = (sha, p) => { try { return git("rev-parse", "--verify", "--quiet", p === "." ? `${sha}^{tree}` : `${sha}:${p}`); } catch { return "absent"; } };
  const keys = (sha) => {
    const { list } = generateSteps(dir, { host: "linux", runner: "right-release" });
    return new Map(list.checks.map((c) => [c.id, crypto.createHash("sha256").update(JSON.stringify([c.cmd, c.reads.map((p) => [p, object(sha, p)])])).digest("hex")]));
  };
  return { dir, write, git, commit, keys };
}

test("a change inside a crate runs that crate's listing again; a new, lost or renamed file and a manifest run every listing; another change runs none", { skip: haveCargo ? false : `${NO_CARGO}: the step list of a Cargo workspace cannot be made` }, (t) => {
  const { dir, write, git, commit, keys } = cargoRepo(t);
  let before = keys(commit("one"));
  const rows = ["cargo-package-list:a", "cargo-package-list:b"];
  assert.deepEqual([...before.keys()].filter((id) => id.startsWith("cargo-package-list")), rows, "p is never published and x is not in the workspace: neither has a row");
  assert.ok(before.has("cargo-metadata"));
  const step = (change, expected, why) => {
    change();
    const after = keys(commit(why));
    assert.deepEqual(changed(before, after).filter((id) => id.startsWith("cargo-package-list")), expected, why);
    assert.ok(changed(before, after).includes("cargo-metadata"), "a check that reads the repository runs again on any change");
    before = after;
  };
  const edit = (f, text) => () => write(f, text);
  step(edit("crates/a/src/lib.rs", "pub fn a() {}\n"), ["cargo-package-list:a"], "an edit in a");
  step(edit("crates/b/src/lib.rs", "pub fn b() {}\n"), ["cargo-package-list:b"], "an edit in b: a depends on b, and its listing does not read b's code");
  step(edit("crates/a/README.md", "a\n"), rows, "a new file in a: every row looks for every member's targets by name");
  step(edit("crates/a/README.md", "a, changed\n"), ["cargo-package-list:a"], "and an edit to it is a's alone");
  step(edit("crates/b/src/bin/tool.rs", "fn main() {}\n"), rows, "a new target in b");
  step(() => git("mv", "crates/b/src/bin/tool.rs", "crates/b/src/bin/other.rs"), rows, "a target renamed");
  step(() => git("rm", "-q", "crates/b/src/bin/other.rs"), rows, "a target taken away");
  step(edit("crates/b/Cargo.toml", crateToml("b", 'description = "b"\n')), rows, "a member's manifest");
  step(edit("crates/p/Cargo.toml", crateToml("p", 'publish = false\ndescription = "p"\n')), rows, "the manifest of a member with no row");
  step(edit("crates/p/src/lib.rs", "pub fn p() {}\n"), [], "an edit inside a member with no row");
  step(edit("crates/p/src/main.rs", "fn main() {}\n"), rows, "a new target in a member with no row");
  step(edit("vendor/v/Cargo.toml", crateToml("v", 'description = "v"\n')), rows, "a path dependency's manifest");
  step(edit("vendor/v/src/lib.rs", "pub fn v() {}\n"), [], "an edit inside a path dependency");
  step(edit("crates/x/src/lib.rs", "pub fn x() {}\n"), [], "an edit in a crate left out of the workspace");
  step(edit("crates/NOTES.md", "notes\n"), rows, "a new file where members are looked for");
  step(edit("Cargo.toml", `${MINI["Cargo.toml"]}\n[workspace.package]\nlicense = "MIT"\n`), rows, "the workspace's manifest");
  step(edit("Cargo.lock", "version = 4\n# changed\n"), rows, "the lockfile");
  step(edit("rust-toolchain.toml", `${TOOLCHAIN}# changed\n`), rows, "the toolchain file");
  step(edit(".cargo/config.toml", "[net]\noffline = true\n\n[term]\nquiet = false\n"), rows, "cargo's settings");
  step(edit(".cargo/extra.toml", "\n"), rows, "a new file of cargo's settings");
  step(edit(".gitignore", "target\n*.tmp\n"), rows, "what the listing leaves out");
  step(edit("README.md", "mini, changed\n"), [], "the repository's README");
  step(edit("docs/notes.md", "notes\n"), [], "a new folder outside the crates");
  step(edit("packages/a/src/index.ts", "export {};\n"), [], "other code");
  // A crate that starts to name a file outside its folder reads it from that commit on.
  step(edit("crates/b/Cargo.toml", crateToml("b", 'readme = "../../README.md"\n')), rows, "b's manifest now names the README");
  step(edit("README.md", "mini, changed again\n"), ["cargo-package-list:b"], "and b's listing reads it");
  // The step list holds the same reads and word the functions give for the same commit.
  const { list } = generateSteps(dir, { host: "linux", runner: "right-release" });
  const tracked = trackedFiles(dir);
  const ws = cargoWorkspace(".", tracked, { read: (f) => fs.readFileSync(path.join(dir, f), "utf8"), parse: toml });
  for (const name of ["a", "b"]) {
    const check = list.checks.find((c) => c.id === `cargo-package-list:${name}`);
    assert.deepEqual(check.reads, cargoPackageReads(listRow(name), { tracked, workspace: () => ws, isLink: () => false }));
    assert.equal(check.cmd, `right-release scan --inputs=${ws.layout} cargo-package-list:${name}`);
  }
});

test("a link in a crate, and a workspace that cannot be read, put the listing back on the whole repository with no word", { skip: process.platform === "win32" ? "makes a link" : haveCargo ? false : NO_CARGO }, (t) => {
  const { dir, write, commit, keys } = cargoRepo(t);
  commit("one");
  const row = (id) => generateSteps(dir, { host: "linux", runner: "right-release" }).list.checks.find((c) => c.id === id);
  fs.symlinkSync("../../README.md", path.join(dir, "crates/b/README.md"));
  commit("a link");
  assert.deepEqual([row("cargo-package-list:b").reads, row("cargo-package-list:b").cmd], [["."], "right-release scan cargo-package-list:b"]);
  assert.notDeepEqual(row("cargo-package-list:a").reads, ["."], "a's listing does not list b's link");
  write("Cargo.toml", '[workspace]\nmembers = ["crates/[ab]", "crates/p"]\nexclude = ["crates/x"]\nresolver = "2"\n');
  const sha = commit("a pattern this code does not read");
  for (const id of ["cargo-package-list:a", "cargo-package-list:b"]) assert.deepEqual([row(id).reads, row(id).cmd], [["."], `right-release scan ${id}`]);
  assert.equal(keys(sha).size > 0, true);
});

test("cargo itself: a listing is the same in a tree that holds only what its row reads and the names of the other files, and fails without the names", { skip: haveCargo ? false : NO_CARGO }, (t) => {
  const full = temp(t, "rk-reads-cargo-full-");
  const write = writer(full);
  const { "Cargo.lock": _lock, ...files } = MINI; // cargo writes the lockfile below
  for (const [f, text] of Object.entries({ ...files, "crates/a/src/lib.rs": "pub fn a() {}\n", "crates/a/README.md": "a\n", "crates/b/src/lib.rs": "pub fn b() {}\n", "crates/b/tests/t.rs": "#[test]\nfn t() {}\n" })) write(f, text);
  const cargo = (cwd, ...args) => { try { return { ok: true, out: execFileSync("cargo", args, { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], env: { ...process.env, CARGO_TERM_COLOR: "never" } }) }; } catch (error) { return { ok: false, out: String(error.stderr) }; } };
  const locked = cargo(full, "generate-lockfile", "--offline");
  assert.ok(locked.ok, locked.out);
  const repo = (dir) => { for (const args of [["init", "-q", "-b", "main"], ["add", "-A"], ["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "one"]]) execFileSync("git", args, { cwd: dir }); };
  repo(full);
  const tracked = trackedFiles(full);
  const ws = cargoWorkspace(".", tracked, { read: (f) => fs.readFileSync(path.join(full, f), "utf8"), parse: toml });
  const listing = (dir, name) => cargo(dir, "package", "-p", name, "--list", "--allow-dirty", "--locked", "--offline");
  for (const name of ["a", "b"]) {
    const reads = cargoPackageReads(listRow(name), { tracked, workspace: () => ws, isLink: () => false });
    assert.notDeepEqual(reads, ["."]);
    const whole = listing(full, name);
    assert.ok(whole.ok, whole.out);
    assert.match(whole.out, /^src\/lib\.rs$/m);
    const narrow = (names) => {
      const dir = temp(t, "rk-reads-cargo-narrow-");
      for (const f of tracked) {
        const read = reads.some((p) => under(f, p));
        if (!read && !names) continue;
        fs.mkdirSync(path.dirname(path.join(dir, f)), { recursive: true });
        if (read) fs.copyFileSync(path.join(full, f), path.join(dir, f)); else fs.writeFileSync(path.join(dir, f), "");
      }
      repo(dir);
      return listing(dir, name);
    };
    assert.deepEqual(narrow(true), whole, `${name}: its reads and the other files' names`);
    const bare = narrow(false);
    assert.equal(bare.ok, false, `${name}: without the other members' files cargo cannot load the workspace`);
    assert.match(bare.out, /no targets specified in the manifest/);
  }
});

test("on this repository every crate listing names what it reads: its crate, every manifest of the workspace and the settings, and no other crate's code", () => {
  const list = repositoryPlan().gate;
  const tracked = trackedFiles(ROOT);
  const listings = list.checks.filter((c) => c.id.startsWith("cargo-package-list:"));
  // The committed gate acceptance fixture is its own Cargo workspace.
  // It has a different layout word and must never read the root crates.
  const liveFixtureDir = "docs/gate-acceptance/live-fixture";
  const fixtureId = "cargo-package-list:" + liveFixtureDir + ":rk_live";
  const fixture = listings.filter((c) => c.id === fixtureId);
  assert.equal(fixture.length, 1);
  assert.deepEqual(fixture[0].reads, [".cargo", ".gitignore", liveFixtureDir + "/Cargo.lock", liveFixtureDir + "/Cargo.toml", liveFixtureDir + "/native", liveFixtureDir + "/rust-toolchain.toml", "rust-toolchain.toml"]);
  assert.match(fixture[0].cmd, / scan --inputs=[0-9a-f]{32} cargo-package-list:/);
  // A crate of another Cargo workspace in this repository is named with that workspace's folder; the root's are not.
  const nested = listings.filter((c) => c.id.split(":").length > 2);
  const checks = listings.filter((c) => !nested.includes(c));
  assert.ok(checks.length > 200, `${checks.length} crate listings`);
  // Counted here from the tracked files, not from the code under test: the root workspace takes crates/*.
  const root = toml(fs.readFileSync(path.join(ROOT, "Cargo.toml"), "utf8"));
  assert.deepEqual(root.workspace.members, ["crates/*"]);
  const members = tracked.filter((f) => /^crates\/[^/]+\/Cargo\.toml$/.test(f) && !root.workspace.exclude.includes(path.posix.dirname(f)));
  assert.ok(members.length >= checks.length);
  const nameAt = new Map(members.map((f) => [toml(fs.readFileSync(path.join(ROOT, f), "utf8")).package.name, path.posix.dirname(f)]));
  const words = new Set();
  for (const check of checks) {
    const name = check.id.slice("cargo-package-list:".length);
    const dir = nameAt.get(name);
    assert.ok(dir, `${name} is a member`);
    assert.equal(check.reads.includes("."), false, `${check.id} does not read the repository`);
    const reads = new Set(check.reads);
    for (const f of [dir, "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".gitignore", ".cargo", ...members.filter((m) => path.posix.dirname(m) !== dir)]) assert.ok(reads.has(f), `${check.id} reads ${f}`);
    for (const p of check.reads) assert.ok(p === dir || path.posix.basename(p) === "Cargo.toml" || ["Cargo.lock", "rust-toolchain.toml", ".gitignore", ".cargo"].includes(p), `${check.id} reads ${p}`);
    const word = /^(.*) scan (--inputs=[0-9a-f]{32}) (\S+)$/.exec(check.cmd);
    assert.deepEqual(word?.slice(1), [RUNNER, word?.[2], check.id], check.cmd);
    words.add(word[2]);
  }
  assert.equal(words.size, 1, "one workspace, one word");
  // A change to one of these runs no crate listing again, and a change in a crate runs that crate's only.
  const reading = (f) => checks.filter((c) => c.reads.some((p) => under(f, p))).map((c) => c.id);
  for (const f of ["README.md", "docs/CI.md", "packages/release/CHANGELOG.md", "packages/onboarding/src/index.ts", ".github/workflows/ci.yml", "pnpm-lock.yaml"]) assert.deepEqual(reading(f), [], f);
  const one = checks[0].id.slice("cargo-package-list:".length);
  const inside = tracked.find((f) => f.startsWith(`${nameAt.get(one)}/src/`));
  assert.ok(inside, `${one} has a source file`);
  assert.deepEqual(reading(inside), [checks[0].id]);
  assert.equal(reading(`${nameAt.get(one)}/Cargo.toml`).length, checks.length);
  // The other workspaces: each listing reads its own workspace and the settings above it, and none of the root's code,
  // so a change in the root's crates runs no listing of theirs and a change in theirs runs no listing of the root's.
  const roots = [...new Set(tracked.filter((f) => f !== "Cargo.toml" && path.posix.basename(f) === "Cargo.toml" && Array.isArray(toml(fs.readFileSync(path.join(ROOT, f), "utf8")).workspace?.members)).map((f) => path.posix.dirname(f)))];
  for (const check of nested) {
    const [, dir, name] = check.id.split(":");
    assert.ok(roots.includes(dir), `${check.id} is named for a workspace of this repository`);
    const member = toml(fs.readFileSync(path.join(ROOT, dir, "Cargo.toml"), "utf8")).workspace.members.map((m) => path.posix.join(dir, m)).find((m) => tracked.includes(`${m}/Cargo.toml`) && toml(fs.readFileSync(path.join(ROOT, m, "Cargo.toml"), "utf8")).package.name === name);
    assert.ok(member, `${name} is a member of ${dir}`);
    assert.equal(check.reads.includes("."), false, `${check.id} does not read the repository`);
    for (const f of [member, `${dir}/Cargo.toml`, `${dir}/Cargo.lock`]) assert.ok(check.reads.includes(f), `${check.id} reads ${f}`);
    for (const p of check.reads) assert.ok(under(p, dir) || ["rust-toolchain.toml", ".gitignore", ".cargo"].includes(p), `${check.id} reads ${p}`);
    assert.match(check.cmd, /^(.*) scan --inputs=[0-9a-f]{32} (\S+)$/, check.cmd);
    assert.deepEqual(reading(inside).filter((id) => id === check.id), [], `a change in ${one} does not run ${check.id}`);
    const own = tracked.find((f) => f.startsWith(`${member}/src/`));
    assert.ok(own, `${name} has a source file`);
    assert.deepEqual(listings.filter((c) => c.reads.some((r) => under(own, r))).map((c) => c.id), [check.id], `a change in ${name} runs its listing only`);
  }
  assert.ok(nested.length >= 1 && nested.some((c) => c.id === "cargo-package-list:docs/gate-acceptance/live-fixture:rk_live"), "the live fixture's crate is listed in its own workspace");
});

test("the step list of a repository that holds the checker leaves the feed out of the checker's word and names it in the checks that may open it; elsewhere the feed stays in the word", (t) => {
  const { dir, write, commit } = rustRepo(t);
  write("Package.swift", "// swift-tools-version:5.9\n");
  write("Package.resolved", { pins: [], version: 2 });
  write("tool/cli/right-release.mjs", "export {};\n");
  commit("a Swift package and a checker without a feed");
  const tool = path.join(dir, "tool");
  const feed = `tool/${VERSION_FEED}`;
  const steps = (options = {}) => generateSteps(dir, { host: "linux", runner: "right-release", ...options }).list;
  const reads = (list, id) => list.checks.find((c) => c.id === id).reads;
  const naming = (list) => list.checks.filter((c) => c.reads.some((p) => p.endsWith(VERSION_FEED))).map((c) => c.id);

  // The checker that runs this test is not in the temporary repository: the whole word, and no check names a feed.
  const outside = steps();
  assert.ok(outside.fingerprints.includes(checkerFingerprint()));
  assert.equal(outside.fingerprints.includes(checkerFingerprint(undefined, { without: [VERSION_FEED] })), false);
  assert.deepEqual(naming(outside), []);
  assert.deepEqual(reads(outside, "swift-lock"), ["Package.resolved", "Package.swift"]);

  // A checker in the repository whose commit holds no feed: the same.
  const bare = steps({ checkerDir: tool });
  assert.ok(bare.fingerprints.includes(checkerFingerprint(tool)));
  assert.deepEqual(naming(bare), []);

  // With the feed in the commit: out of the word, and in the reads of the rule that is not shown not to open it.
  write(feed, { npm: { a: "1.0.0" } });
  commit("the feed");
  const inside = steps({ checkerDir: tool });
  assert.ok(inside.fingerprints.includes(checkerFingerprint(tool, { without: [VERSION_FEED] })));
  assert.equal(inside.fingerprints.includes(checkerFingerprint(tool)), false);
  assert.deepEqual(reads(inside, "swift-lock"), ["Package.resolved", "Package.swift", feed]);
  // json-parse holds it as one of the files it parses. No other check names it.
  assert.deepEqual(naming(inside), ["json-parse", "swift-lock"]);
  assert.ok(inside.checks.some((c) => c.id.startsWith("cargo-package-list:")) && inside.checks.some((c) => c.id === "rustfmt"), "the listed rules are in this list");
  for (const c of inside.checks) assert.ok(c.reads.some((p) => under(feed, p)) || FEED_NOT_READ.includes(c.id.split(":")[0]), c.id);

  // A new version in the feed changes no fingerprint, and only the feed's own object in what the checks read.
  write(feed, { npm: { a: "1.0.1" } });
  commit("a published version");
  const after = steps({ checkerDir: tool });
  assert.deepEqual(after.fingerprints, inside.fingerprints);
  assert.deepEqual(after.checks, inside.checks);
});

// ---- FEED_NOT_READ held on every run (orthic#36, reviewer's condition on rightkit#2297) ----

test("watchOpens: an open of a watched file by any of the calls that open a file is named; no other file is; the calls are put back", async (t) => {
  const dir = temp(t);
  const write = writer(dir);
  write("feed.json", { a: 1 });
  write("other.json", { b: 2 });
  const feed = path.join(dir, "feed.json");
  const originals = [fs.readFileSync, fs.openSync, fs.promises.readFile, fs.createReadStream];
  const opened = (run) => watchOpens([feed], run);
  assert.deepEqual(await opened(async () => { fs.readFileSync(path.join(dir, "other.json")); }), [], "another file");
  assert.deepEqual(await opened(async () => {}), [], "nothing");
  assert.deepEqual(await opened(async () => { fs.readFileSync(feed); }), [feed], "readFileSync");
  assert.deepEqual(await opened(async () => { fs.closeSync(fs.openSync(feed, "r")); }), [feed], "openSync");
  assert.deepEqual(await opened(async () => { await fs.promises.readFile(feed); }), [feed], "promises.readFile");
  assert.deepEqual(await opened(async () => { await (await fs.promises.open(feed)).close(); }), [feed], "promises.open");
  assert.deepEqual(await opened(async () => { await new Promise((resolve, reject) => fs.readFile(feed, (e) => (e ? reject(e) : resolve()))); }), [feed], "readFile with a callback");
  assert.deepEqual(await opened(async () => { const stream = fs.createReadStream(feed); await new Promise((resolve) => { stream.once("close", resolve); stream.destroy(); }); }), [feed], "createReadStream");
  assert.deepEqual(await opened(async () => { fs.readFileSync(pathToFileURL(feed)); }), [feed], "a URL");
  assert.deepEqual(await opened(async () => { fs.readFileSync(Buffer.from(feed)); }), [feed], "a path as bytes");
  assert.deepEqual(await opened(async () => { fs.readFileSync(path.join(dir, "sub", "..", "feed.json")); }), [feed], "a path that is not normal");
  const named = process.cwd();
  assert.deepEqual(await opened(async () => { fs.readFileSync(path.relative(named, feed)); }), [feed], "a path from the folder it runs in");
  assert.deepEqual(await opened(async () => { fs.readFileSync(feed); fs.readFileSync(feed); }), [feed], "named once");
  await assert.rejects(opened(async () => { throw new Error("stopped"); }), /stopped/);
  assert.deepEqual([fs.readFileSync, fs.openSync, fs.promises.readFile, fs.createReadStream], originals, "put back, also after a run that threw");
});

test("scan: a rule that FEED_NOT_READ says does not open the version feed is refused when it does", async (t) => {
  const { dir, write, git, commit } = rustRepo(t);
  write("tool/cli/right-release.mjs", "export {};\n");
  write(`tool/${VERSION_FEED}`, { npm: { a: "1.0.0" } });
  commit("a checker with its feed");
  const tool = path.join(dir, "tool");
  const feed = path.join(tool, VERSION_FEED);
  const lines = [];
  const scan = (argv, { reading = [], ...more } = {}) => {
    lines.length = 0;
    const run = async (...args) => { for (const f of reading) { fs.readFileSync(f); await fs.promises.readFile(f); } return runScans(...args); };
    return scanCommand(argv, { cwd: dir, checkerDir: tool, out: () => {}, err: (l) => lines.push(l), hold: async () => 0, run, ...more });
  };
  assert.ok(FEED_NOT_READ.includes("node-check") && FEED_NOT_READ.includes("json-parse"));
  // A rule that does not open the feed passes, as it did.
  assert.equal(await scan(["node-check"]), 0, lines.join("\n"));
  assert.equal(await scan(["toml-parse"]), 0, lines.join("\n"));
  // The same rule, made to open the feed: refused, with the rule and the feed named.
  for (const rule of ["node-check", "toml-parse", "yaml-parse"]) {
    assert.equal(await scan([rule], { reading: [feed] }), 1, rule);
    assert.match(lines.join("\n"), new RegExp(`FAIL ${rule}: the rule opened the version feed \\(tool/${VERSION_FEED}\\)`), rule);
  }
  // Also when it is given files that are not the feed, and when it opens the feed by a path of the checker's folder.
  assert.equal(await scan(["json-parse", "data/a.json"], { reading: [feed] }), 1, "json-parse is given another file");
  assert.equal(await scan(["json-parse", "data/a.json"], { reading: [path.join(dir, "tool", VERSION_FEED)] }), 1);
  // json-parse may open the feed where the feed is one of the files it checks.
  assert.equal(await scan(["json-parse", `tool/${VERSION_FEED}`], { reading: [feed] }), 0, lines.join("\n"));
  assert.equal(await scan(["json-parse"], { reading: [feed] }), 0, lines.join("\n"));
  // A checker that is not in the repository has no feed in the commit: nothing to hold the rule to.
  assert.equal(await scan(["node-check"], { reading: [feed], checkerDir: CHECKER_DIR }), 0, lines.join("\n"));
});

test("cargoWorkspace: a tracked .cargo or .cargo/config* that is a link sends the workspace back to the whole repository", () => {
  const at = (files, links, ws = ".") => cargoWorkspace(ws, Object.keys(files), { read: (f) => files[f], parse: toml, isLink: (f) => links.includes(f) });
  // An ordinary file: unchanged, and a workspace that is not given isLink is read as before.
  assert.deepEqual(at(MINI, []).manifests, MINI_MANIFESTS, "an ordinary .cargo/config.toml");
  assert.deepEqual(cargoOf(MINI).manifests, MINI_MANIFESTS, "no isLink");
  assert.deepEqual(at(MINI, ["README.md", "other/.cargo"]).manifests, MINI_MANIFESTS, "a link elsewhere");
  // A link for the folder: tracked as `.cargo` itself, with nothing below it.
  const { ".cargo/config.toml": _config, ...linkedDir } = { ...MINI, ".cargo": "../shared/cargo" };
  assert.equal(at(linkedDir, [".cargo"]), null, "a .cargo that is a link");
  assert.deepEqual(at(linkedDir, []).manifests, MINI_MANIFESTS, "the same path as a file that is not a link");
  // A link for the file, under either name cargo reads.
  assert.equal(at(MINI, [".cargo/config.toml"]), null, "a .cargo/config.toml that is a link");
  assert.equal(at({ ...MINI, ".cargo/config": "" }, [".cargo/config"]), null, "a .cargo/config that is a link");
  assert.deepEqual(at({ ...MINI, ".cargo/config": "" }, []).manifests, MINI_MANIFESTS, "and an ordinary one");
  // Above the workspace's folder counts as it does for `paths` and [patch].
  const deep = Object.fromEntries(Object.entries(MINI).map(([f, text]) => [f === ".cargo/config.toml" ? f : `sub/${f}`, text]));
  assert.ok(at(deep, [], "sub"), "an ordinary file above");
  assert.equal(at(deep, [".cargo/config.toml"], "sub"), null, "a link above the workspace");
  assert.equal(at({ ...deep, "sub/.cargo": "x" }, ["sub/.cargo"], "sub"), null, "a link in the workspace's folder");
  // The rows of such a workspace read the repository.
  const row = listRow("b");
  const files = { ...MINI };
  const reads = (links) => cargoPackageReads(row, { tracked: Object.keys(files), workspace: (dir) => at(files, links, dir), isLink: () => false });
  assert.notDeepEqual(reads([]), ["."]);
  assert.deepEqual(reads([".cargo/config.toml"]), ["."]);
});

test("trackedLinks: the paths git holds as links (mode 120000) are named, with no link made on disk; the step list reads the repository for a link .cargo", (t) => {
  const { dir, write, git, commit } = rustRepo(t);
  write(".cargo/config.toml", "[net]\noffline = true\n");
  commit("an ordinary config");
  assert.deepEqual([...trackedLinks(dir)], []);
  const row = () => generateSteps(dir, { host: "linux", runner: "right-release" }).list.checks.find((c) => c.id === "cargo-package-list:a");
  assert.notDeepEqual(row().reads, ["."], "an ordinary file: the crate and what it reads");
  // The config becomes a link in the index, as a checkout that makes links holds it.
  const blob = execFileSync("git", ["hash-object", "-w", "--stdin"], { cwd: dir, input: "../shared/config.toml", encoding: "utf8" }).trim();
  git("update-index", "--cacheinfo", `120000,${blob},.cargo/config.toml`);
  assert.deepEqual([...trackedLinks(dir)], [".cargo/config.toml"]);
  // The worktree file still exists as a plain file, as on a machine that cannot make links: the commit's mode decides.
  assert.deepEqual(row().reads, ["."], "a link config: the whole repository");
  // `.cargo` itself as a link.
  git("update-index", "--force-remove", ".cargo/config.toml");
  fs.rmSync(path.join(dir, ".cargo"), { recursive: true });
  git("update-index", "--add", "--cacheinfo", `120000,${blob},.cargo`);
  assert.deepEqual([...trackedLinks(dir)], [".cargo"]);
  assert.deepEqual(row().reads, ["."], "a link .cargo: the whole repository");
});
