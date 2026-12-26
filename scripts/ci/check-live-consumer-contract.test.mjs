// check-live-consumer: the workflow holds its contract (a hand-started, read-only check that holds no key and publishes nothing), and the
// check (scripts/ci/live-consumer.mjs) does what the plan says: crates pinned exactly and never a path, one check for the set and then
// one crate at a time when it fails, a native library named as the machine's, feature rows, npm installs and imports, and five minutes
// of asking for a version the registry does not show yet. Fakes stand in for cargo, npm and the registry; the folders are real.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";
import {
  FIVE_MINUTES, THIRTY_SECONDS, assetsOf, cargoManifest, classifyFailure, featureRow, featureSetsOf, findVersion, importCheckSource,
  judgeSurface, main, npmSurface, optionalPeers, parseInputs, preflightProblems, realExec, realFetchText, registerAssetHook, renderTable,
  runLive, sizeOf, sparseIndexPath, surfaceSummary, verdict, waitFor,
} from "./live-consumer.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const WORKFLOW = path.join(ROOT, ".github", "workflows", "check-live-consumer.yml");
const CRATE_WORKFLOW = path.join(ROOT, ".github", "workflows", "publish-crate-owner.yml");
const CHECK = "Check the crates and packages the way a consumer takes them";
const TOOLCHAIN = "Install the Rust toolchain rust-toolchain.toml pins";
const LIBS = "Install the Linux system libraries RightKit crates build against";
const made = [];
const tmp = (prefix) => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix)); made.push(dir); return dir; };

const stepsOf = (job) => job.steps ?? [];
export function stepNamed(job, name) {
  const found = stepsOf(job).filter((s) => s.name === name);
  assert.equal(found.length, 1, `exactly one step named "${name}"`);
  return found[0];
}
const load = () => parseYaml(fs.readFileSync(WORKFLOW, "utf8"));
const clone = (value) => JSON.parse(JSON.stringify(value));

/** The contract of the workflow's shape. Throws an AssertionError naming the first statement that does not hold. */
export function assertLiveDoc(doc) {
  assert.deepEqual(Object.keys(doc.on), ["workflow_dispatch"], "a run is started by hand, and nothing else starts it");
  const inputs = doc.on.workflow_dispatch.inputs;
  assert.deepEqual(Object.keys(inputs).sort(), ["crates", "packages", "system"], "three inputs: crates, packages, system");
  assert.equal(inputs.crates.type, "string");
  assert.equal(String(inputs.crates.default ?? ""), "", "no crate is checked unless named");
  assert.equal(inputs.packages.type, "string");
  assert.equal(String(inputs.packages.default ?? ""), "", "no package is checked unless named");
  assert.equal(inputs.system.type, "choice", "the system is one of three, not free text");
  assert.deepEqual(inputs.system.options, ["linux", "macos", "windows"]);
  assert.equal(inputs.system.default, "linux");
  assert.deepEqual(doc.permissions, { contents: "read" }, "the job reads the repository and nothing more");
  assert.deepEqual(Object.keys(doc.jobs), ["consume"], "one job");
  const job = doc.jobs.consume;
  assert.equal(job.environment, undefined, "no environment: no key is given to this job");
  assert.equal(job.permissions, undefined, "the workflow's read-only permissions hold");
  assert.equal(job.needs, undefined);
  assert.doesNotMatch(JSON.stringify(doc), /secrets\.|id-token|NPM_TOKEN|CARGO_REGISTRY_TOKEN/, "no secret reaches the check");
  assert.doesNotMatch(JSON.stringify(doc), /npm publish|cargo publish|owner-upload|publish-(?:crate|npm)-owner\.yml/, "nothing is published");
  const checkout = stepsOf(job)[0];
  assert.match(String(checkout.uses), /^actions\/checkout@/);
  assert.equal(String(checkout.with?.["persist-credentials"]), "false", "the checkout keeps no credential");
  assert.ok(stepsOf(job).some((s) => String(s.uses ?? "").startsWith("actions/setup-node@")), "node is set up, and its version is named");
  const check = stepNamed(job, CHECK);
  assert.equal(check.run, "node scripts/ci/live-consumer.mjs", "the check is the one script");
  assert.equal(check.env?.CRATES, "${{ inputs.crates }}");
  assert.equal(check.env?.PACKAGES, "${{ inputs.packages }}");
  assert.equal(check.env?.SYSTEM, "${{ inputs.system }}");
  const toolchain = stepNamed(job, TOOLCHAIN);
  assert.equal(toolchain.if, "${{ inputs.crates != '' }}", "the toolchain is installed for the crates");
  assert.match(toolchain.run, /rust-toolchain\.toml/, "the toolchain is the one the checkout pins");
  const libs = stepNamed(job, LIBS);
  assert.equal(libs.if, "${{ inputs.crates != '' && inputs.system == 'linux' }}", "the Linux libraries are for Linux crates");
  const apt = (text) => /sudo apt-get install -y --no-install-recommends [^\n]*/.exec(text)[0];
  assert.equal(apt(libs.run), apt(fs.readFileSync(CRATE_WORKFLOW, "utf8")), "the libraries are those publish-crate-owner.yml installs");
  return true;
}

test("the committed check-live-consumer workflow holds its contract", () => {
  assert.equal(assertLiveDoc(load()), true);
});

export const mutations = [
  ["a secret reaches the check", (d) => { stepNamed(d.jobs.consume, CHECK).env.NPM_TOKEN = "${{ secrets.NPM_TOKEN }}"; }],
  ["an environment is named", (d) => { d.jobs.consume.environment = "release"; }],
  ["the check may write", (d) => { d.permissions = { contents: "write" }; }],
  ["a push starts the check", (d) => { d.on.push = {}; }],
  ["the system is free text", (d) => { d.on.workflow_dispatch.inputs.system.type = "string"; }],
  ["the crates have a default", (d) => { d.on.workflow_dispatch.inputs.crates.default = "rightkit-fs@0.1.2"; }],
  ["a publication is added", (d) => { stepsOf(d.jobs.consume).push({ name: "Publish", run: "npm publish --access public" }); }],
  ["the check is not the script", (d) => { stepNamed(d.jobs.consume, CHECK).run = "true"; }],
  ["the check takes the packages from nowhere", (d) => { delete stepNamed(d.jobs.consume, CHECK).env.PACKAGES; }],
  ["the toolchain is not installed", (d) => { d.jobs.consume.steps = stepsOf(d.jobs.consume).filter((s) => s.name !== TOOLCHAIN); }],
  ["the Linux libraries differ from publish-crate-owner.yml", (d) => { const step = stepNamed(d.jobs.consume, LIBS); step.run = step.run.replace(" librsvg", ""); }],
  ["the checkout keeps its credentials", (d) => { stepsOf(d.jobs.consume)[0].with["persist-credentials"] = "true"; }],
  ["the job is named an environment through a second job", (d) => { d.jobs.gate = { "runs-on": "ubuntu-24.04", environment: "release", steps: [{ run: "true" }] }; }],
];

test("each mutation of the workflow fails the contract by an assertion", () => {
  for (const [name, mutate] of mutations) {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertLiveDoc(clone(doc)), assert.AssertionError, `mutation: ${name}`);
  }
});

test("inputs: name@version tokens separated by spaces; a system is one of three; nothing at all is refused", () => {
  assert.deepEqual(parseInputs({ crates: "rightkit-fs@0.1.2 rightkit-db@0.2.0", packages: "@rightkit/logs@0.1.6", system: "macos" }), {
    crates: [{ name: "rightkit-fs", version: "0.1.2" }, { name: "rightkit-db", version: "0.2.0" }],
    packages: [{ name: "@rightkit/logs", version: "0.1.6" }],
    system: "macos",
  });
  assert.throws(() => parseInputs({ crates: "rightkit-fs" }), /is not name@version/, "a crate without a version");
  assert.throws(() => parseInputs({ crates: "rightkit-fs@0.1.2 rightkit-fs@0.1.3" }), /named twice/);
  assert.throws(() => parseInputs({ packages: "@rightkit/logs@^0.1.6" }), /is not name@version/, "a range is not a version");
  assert.throws(() => parseInputs({ crates: "rightkit-fs@0.1.2;rm" }), /is not name@version/, "a token with a symbol is refused");
  assert.throws(() => parseInputs({ system: "solaris", crates: "rightkit-fs@0.1.2" }), /system must be/);
  assert.throws(() => parseInputs({}), /name at least one/);
});

test("the sparse index path follows cargo's layout, and a version is found or told absent or yanked", () => {
  assert.equal(sparseIndexPath("rightkit-fs"), "ri/gh/rightkit-fs");
  assert.equal(sparseIndexPath("ab"), "2/ab");
  assert.equal(sparseIndexPath("abc"), "3/a/abc");
  assert.equal(sparseIndexPath("a"), "1/a");
  const index = [JSON.stringify({ vers: "0.1.1", yanked: true, features: {} }), JSON.stringify({ vers: "0.1.2", yanked: false, features: { a: [] }, features2: { b: ["dep:x"] } })].join("\n");
  assert.deepEqual(findVersion(index, "0.1.2"), { yanked: false, features: ["a", "b"] });
  assert.equal(findVersion(index, "0.1.1").yanked, true);
  assert.equal(findVersion(index, "0.9.0"), null);
});

test("feature rows: the default is no change, --all-features is every feature, and a token the check cannot express is named", () => {
  assert.deepEqual(featureRow([], ["a"]), { features: [], defaultFeatures: true, left: [] });
  assert.deepEqual(featureRow(["--all-features"], ["a", "b"]), { features: ["a", "b"], defaultFeatures: true, left: [] });
  assert.deepEqual(featureRow(["--no-default-features", "--features", "a,b"], []), { features: ["a", "b"], defaultFeatures: false, left: [] });
  assert.deepEqual(featureRow(["--features=x"], []).features, ["x"]);
  assert.deepEqual(featureRow(["--frobnicate"], []).left, ["--frobnicate"]);
  const config = { rust: { "rightkit-http": { featureSets: [["--all-features"], ["--features", "async"]] } } };
  assert.deepEqual(featureSetsOf("rightkit-http", "linux", config), [["--all-features"], ["--features", "async"]], "the test rows of the gate config");
  assert.ok(featureSetsOf("rightkit-unknown", "linux", { rust: {} }).length >= 1, "a crate with no entry gets the check's default rows");
});

test("the manifest pins each crate exactly and names no path, no git source and no patch", () => {
  const text = cargoManifest([{ name: "rightkit-fs", version: "0.1.2" }, { name: "rightkit-db", version: "0.2.0", features: ["async"], defaultFeatures: false }]);
  assert.match(text, /^rightkit-fs = \{ version = "=0\.1\.2" \}$/m);
  assert.match(text, /^rightkit-db = \{ version = "=0\.2\.0", default-features = false, features = \["async"\] \}$/m);
  assert.doesNotMatch(text, /path\s*=|\[patch|git\s*=/);
});

test("a missing native library is named as the machine's; any other failure is the crate's", () => {
  assert.deepEqual(classifyFailure("The system library `gtk+-3.0` required by crate `gtk-sys` was not found."), { kind: "library", library: "gtk+-3.0", crate: "gtk-sys" });
  assert.deepEqual(classifyFailure("Package glib-2.0 was not found in the pkg-config search path."), { kind: "library", library: "glib-2.0" });
  assert.deepEqual(classifyFailure("error[E0432]: unresolved import"), { kind: "crate" });
});

test("a version the registry does not show is asked again for up to five minutes, then the answer is null", async () => {
  let clock = 0;
  const now = () => clock;
  const sleeps = [];
  const sleep = async (ms) => { sleeps.push(ms); clock += ms; };
  assert.deepEqual(await waitFor({ probe: async () => (clock >= 60_000 ? { ok: true } : null), now, sleep }), { ok: true });
  assert.equal(sleeps.length, 2, "asked at 0, 30 seconds and 60 seconds");
  clock = 0;
  sleeps.length = 0;
  assert.equal(await waitFor({ probe: async () => null, now, sleep }), null);
  assert.equal(clock, FIVE_MINUTES, "the wait ends at five minutes");
  assert.equal(sleeps.length, FIVE_MINUTES / THIRTY_SECONDS, "asked every thirty seconds");
  assert.ok(sleeps.every((ms) => ms === THIRTY_SECONDS));
});

test("npm surface: every export that is not test-only is imported; a missing declared file and a skipImport subpath are named", () => {
  const pkg = {
    name: "@rightkit/fx", version: "1.0.0", main: "./dist/index.js",
    exports: { ".": { import: "./dist/index.js", types: "./dist/index.d.ts" }, "./native": "./dist/native.js", "./testing": { development: "./dist/testing.js", default: "./dist/testing.js" }, "./dom": "./dist/dom.js" },
    rightkit: { publishCheck: { skipImport: ["./dom"] } },
  };
  const present = new Map([["dist/index.js", 1], ["dist/index.d.ts", 1], ["dist/native.js", 1], ["dist/testing.js", 1]]);
  const surface = npmSurface(pkg, (file) => present.get(file) ?? null);
  assert.deepEqual(surface.imports, ["@rightkit/fx", "@rightkit/fx/native"]);
  assert.deepEqual(surface.missing, ["dist/dom.js"]);
  // The skipped list follows the manifest's exports order: ./testing comes before ./dom in the fixture above.
  assert.deepEqual(surface.skipped, ["@rightkit/fx/testing (test-only)", "@rightkit/fx/dom (skipImport)"]);
  assert.deepEqual(surface.problems, []);
});

test("the import check imports each spec and reports each one, and the table escapes a pipe", () => {
  const source = importCheckSource(["@rightkit/fx", "@rightkit/fx/native"]);
  assert.match(source, /const specs = \["@rightkit\/fx","@rightkit\/fx\/native"\];/);
  assert.match(source, /await import\(spec\)/);
  assert.equal(renderTable([{ name: "a|b", version: "1", result: "pass", reason: "x\ny" }]), "| name | version | result | reason |\n| --- | --- | --- | --- |\n| a\\|b | 1 | pass | x y |\n");
});

// A package with a JavaScript export, a stylesheet and a json export, and a bin command that is also an export.
const UI = {
  name: "@rightkit/ui", version: "1.0.0", main: "./dist/index.js", bin: { ui: "./cli/ui.mjs" },
  exports: { ".": "./dist/index.js", "./styles.css": "./dist/styles.css", "./package.json": "./package.json", "./cli/ui.mjs": "./cli/ui.mjs" },
};
const UI_FILES = { "dist/index.js": 10, "dist/styles.css": 20, "package.json": 30, "cli/ui.mjs": 40 };
const uiSizes = (overrides = {}) => (file) => ({ ...UI_FILES, ...overrides })[file] ?? null;

test("npm surface: a stylesheet and a json export are only looked at, a bin export is only read, and the rest are imported", () => {
  const surface = npmSurface(UI, uiSizes());
  assert.deepEqual(surface.imports, ["@rightkit/ui"]);
  assert.deepEqual(surface.files, ["dist/styles.css", "package.json"]);
  assert.deepEqual(surface.programs, ["cli/ui.mjs"]);
  assert.deepEqual(surface.problems, []);
  assert.equal(surfaceSummary(surface), "1 export(s) imported, 2 file(s) only looked at, 1 program(s) only read");
  assert.deepEqual(judgeSurface(surface, '{"spec":"@rightkit/ui","ok":true}', [{ file: "cli/ui.mjs", status: 0, output: "" }]), []);
});

test("a missing stylesheet is red and named", () => {
  assert.deepEqual(preflightProblems(npmSurface(UI, uiSizes({ "dist/styles.css": null }))), ["missing file(s): dist/styles.css"]);
});

test("an empty stylesheet is red and named: a file that is only looked at must have content", () => {
  assert.deepEqual(preflightProblems(npmSurface(UI, uiSizes({ "dist/styles.css": 0 }))), ["empty file(s): dist/styles.css"]);
});

test("a program with a syntax error is red: its node --check run is judged and named", () => {
  const surface = npmSurface(UI, uiSizes());
  const problems = judgeSurface(surface, '{"spec":"@rightkit/ui","ok":true}', [{ file: "cli/ui.mjs", status: 1, output: "SyntaxError: Unexpected token" }]);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /^cli\/ui\.mjs is not valid JavaScript \(node --check\): .*SyntaxError: Unexpected token$/);
});

test("a module that ends the process is named: the first export without a result", () => {
  const pkg = { name: "@x/lib", version: "1.0.0", exports: { ".": "./dist/index.js", "./a": "./dist/a.js", "./b": "./dist/b.js", "./c": "./dist/c.js" } };
  const surface = npmSurface(pkg, () => 1);
  assert.deepEqual(surface.imports, ["@x/lib", "@x/lib/a", "@x/lib/b", "@x/lib/c"]);
  const output = '{"spec":"@x/lib","ok":true}\n{"spec":"@x/lib/a","ok":true}\n';
  const problems = judgeSurface(surface, output, []);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /^the import check stopped before @x\/lib\/b, the first export without a result \(2 of 4 printed\)/);
});

test("an import that fails is named with its error, and a line that is not JSON is named", () => {
  const surface = npmSurface({ name: "@x/lib", version: "1.0.0", exports: { ".": "./dist/index.js" } }, () => 1);
  assert.deepEqual(judgeSurface(surface, '{"spec":"@x/lib","ok":false,"error":"boom"}', []), ["import of @x/lib failed: boom"]);
  assert.match(judgeSurface(surface, "{not json", [])[0], /^the import check printed a line that is not JSON: \{not json; first lines of its output: \{not json$/);
});

test("mutation: a stylesheet counted as an import is red, because the import check never prints it", () => {
  const surface = npmSurface(UI, uiSizes());
  const counted = { ...surface, imports: [...surface.imports, "@rightkit/ui/styles.css"] };
  const problems = judgeSurface(counted, '{"spec":"@rightkit/ui","ok":true}', []);
  assert.match(problems.join("; "), /the import check stopped before @rightkit\/ui\/styles\.css/);
});

test("mutation: a bin command counted as an import is red: importing it would run it", () => {
  const surface = npmSurface(UI, uiSizes());
  const counted = { ...surface, imports: [...surface.imports, "@rightkit/ui/cli/ui.mjs"] };
  assert.match(judgeSurface(counted, '{"spec":"@rightkit/ui","ok":true}', []).join("; "), /stopped before @rightkit\/ui\/cli\/ui\.mjs/);
});

// ---- the run, with fakes ----

const indexLine = (version, extra = {}) => JSON.stringify({ vers: version, yanked: false, features: {}, ...extra });

function registryFetch(indexes) {
  const asked = [];
  const fetchText = async (url) => {
    asked.push(url);
    const text = indexes[url.split("/").at(-1)];
    return text === undefined ? { status: 404, text: "" } : { status: 200, text };
  };
  return { fetchText, asked };
}

function fixtureRoot() {
  const root = tmp("rk-live-root-");
  fs.writeFileSync(path.join(root, "rust-toolchain.toml"), 'channel = "1.100.1"\n');
  return root;
}

function clockOf() {
  let t = 0;
  return { now: () => t, sleep: async (ms) => { t += ms; } };
}

/** A cargo stand-in: each call's manifest is kept; a crate named in `failing` makes any check that depends on it fail with its message. */
function cargoFake(calls, failing = {}) {
  return (command, args, opts) => {
    assert.equal(command, "cargo");
    const manifest = fs.readFileSync(path.join(opts.cwd, "Cargo.toml"), "utf8");
    calls.push({ cwd: opts.cwd, manifest });
    for (const [name, message] of Object.entries(failing)) {
      if (new RegExp(`^${name} = \\{`, "m").test(manifest)) return { status: 101, output: message };
    }
    return { status: 0, output: "" };
  };
}

/** An npm stand-in: versions the registry shows, manifests and files each install writes, installs that fail, and exports that do not import. */
function npmFake({ versions = {}, manifests = {}, files = {}, installFails = [], brokenExports = [], silent = [] }, calls) {
  return (command, args, opts) => {
    if (command === process.execPath) {
      const file = args[0];
      const specs = JSON.parse(/^const specs = (.*);$/m.exec(fs.readFileSync(file, "utf8"))[1]);
      calls.push({ file });
      return { status: 0, output: specs.map((spec) => JSON.stringify(brokenExports.includes(spec) ? { spec, ok: false, error: "Cannot find module" } : { spec, ok: true })).join("\n") + "\n" };
    }
    if (args.includes("view")) {
      const spec = args[args.indexOf("view") + 1];
      const at = spec.lastIndexOf("@");
      return versions[spec.slice(0, at)] === spec.slice(at + 1) ? { status: 0, output: `${spec.slice(at + 1)}\n` } : { status: 1, output: "npm error code E404\n" };
    }
    if (args.includes("install")) {
      for (const spec of args.slice(args.indexOf("--save-exact") + 1)) {
        const at = spec.lastIndexOf("@");
        const name = spec.slice(0, at);
        if (installFails.includes(name)) return { status: 1, output: `ERESOLVE ${name}` };
        if (silent.includes(name)) continue; // npm installs nothing for it
        const dir = path.join(opts.cwd, "node_modules", ...name.split("/"));
        fs.mkdirSync(dir, { recursive: true });
        fs.writeFileSync(path.join(dir, "package.json"), JSON.stringify(manifests[name]));
        for (const file of files[name] ?? []) {
          fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
          fs.writeFileSync(path.join(dir, file), "");
        }
      }
      calls.push({ install: args.slice(args.indexOf("--save-exact") + 1) });
      return { status: 0, output: "" };
    }
    throw new Error(`unexpected npm call ${args.join(" ")}`);
  };
}

function deps({ root, scratch, fetchText, exec, clock, config = { rust: {} }, system = "linux" }) {
  return { root, scratch, config, system, exec, fetchText, npm: { command: "npm", prefix: [], shell: false }, sleep: clock.sleep, now: clock.now };
}

test("crates: a set that resolves is checked together once, each crate alone, and each feature row alone; each pin is exact with no path and no patch", async () => {
  const root = fixtureRoot();
  const scratch = tmp("rk-live-scratch-");
  const { fetchText } = registryFetch({ "rightkit-fs": indexLine("0.1.2"), "rightkit-db": indexLine("0.2.0") });
  const calls = [];
  const rows = await runLive(parseInputs({ crates: "rightkit-fs@0.1.2 rightkit-db@0.2.0" }), deps({ root, scratch, fetchText, exec: cargoFake(calls), clock: clockOf() }));
  // Rows: the default check of each crate alone, then each feature row alone. A crate with no config entry has one feature row, --all-features.
  assert.deepEqual(rows.map((r) => [r.name, r.result, r.reason]), [
    ["rightkit-fs", "pass", "default features, alone"],
    ["rightkit-db", "pass", "default features, alone"],
    ["rightkit-fs", "pass", "features --all-features"],
    ["rightkit-db", "pass", "features --all-features"],
  ]);
  // Cargo calls: the set together (first), then each crate alone and its feature row: 1 + 2 + 2.
  assert.equal(calls.length, 5, "one check for the set, then each crate and feature row alone");
  assert.equal(calls.filter((c) => /rightkit-fs/.test(c.manifest) && /rightkit-db/.test(c.manifest)).length, 1, "only the first call holds both crates");
  assert.match(calls[0].manifest, /rightkit-fs = \{ version = "=0\.1\.2" \}/);
  assert.match(calls[0].manifest, /rightkit-db = \{ version = "=0\.2\.0" \}/);
  assert.doesNotMatch(calls[0].manifest, /path\s*=|\[patch/);
  assert.ok(calls[0].cwd.startsWith(scratch), "the project is in the scratch folder");
  assert.equal(fs.existsSync(path.join(calls[0].cwd, "rust-toolchain.toml")), true, "the checkout's toolchain pin is copied");
});

test("crates: a missing native library is named as the machine's, and a crate that passes alone is not failed by its set", async () => {
  const root = fixtureRoot();
  const { fetchText } = registryFetch({ "rightkit-gtk": indexLine("0.1.0"), "rightkit-fs": indexLine("0.1.2") });
  const rows = await runLive(parseInputs({ crates: "rightkit-gtk@0.1.0 rightkit-fs@0.1.2" }), deps({
    root, scratch: tmp("rk-live-scratch-"), fetchText, clock: clockOf(),
    exec: cargoFake([], { "rightkit-gtk": "The system library `gtk+-3.0` required by crate `gtk-sys` was not found." }),
  }));
  const gtk = rows.find((r) => r.name === "rightkit-gtk");
  assert.equal(gtk.result, "missing library");
  assert.match(gtk.reason, /native library gtk\+-3\.0 is missing on this machine: not a fault of the crate/);
  // The crate that passes alone passes; the set, checked together, is red as a set of its own row.
  assert.equal(rows.find((r) => r.name === "rightkit-fs").result, "pass");
  const set = rows.find((r) => r.kind === "set");
  assert.equal(set.result, "fail");
  assert.match(set.reason, /the set does not resolve together/);
});

test("crates: a crate that fails alone is named with cargo's own failure", async () => {
  const root = fixtureRoot();
  const { fetchText } = registryFetch({ "rightkit-db": indexLine("0.2.0"), "rightkit-fs": indexLine("0.1.2") });
  const rows = await runLive(parseInputs({ crates: "rightkit-db@0.2.0 rightkit-fs@0.1.2" }), deps({
    root, scratch: tmp("rk-live-scratch-"), fetchText, clock: clockOf(), exec: cargoFake([], { "rightkit-db": "error[E0432]: unresolved import" }),
  }));
  const db = rows.find((r) => r.name === "rightkit-db");
  assert.equal(db.result, "fail");
  assert.match(db.reason, /cargo check failed: .*error\[E0432\]: unresolved import/);
  // Alone, rightkit-fs passes: the set is red only because the set contains db.
  assert.equal(rows.find((r) => r.name === "rightkit-fs").result, "pass");
  assert.equal(rows.find((r) => r.kind === "set").result, "fail");
});

test("crates: a version the index never shows is red with that reason after five minutes, and nothing is checked", async () => {
  const root = fixtureRoot();
  const clock = clockOf();
  const { fetchText, asked } = registryFetch({});
  const calls = [];
  const rows = await runLive(parseInputs({ crates: "rightkit-fs@0.1.2" }), deps({ root, scratch: tmp("rk-live-scratch-"), fetchText, exec: cargoFake(calls), clock }));
  assert.deepEqual(rows.map((r) => [r.result, r.reason]), [["fail", "not on crates.io after 5 minutes"]]);
  assert.equal(clock.now(), FIVE_MINUTES);
  assert.equal(asked.length, FIVE_MINUTES / THIRTY_SECONDS + 1, "asked at once and then every thirty seconds");
  assert.equal(calls.length, 0);
});

test("crates: a yanked version is red, and a feature row the check cannot express is left out, named", async () => {
  const root = fixtureRoot();
  const yanked = await runLive(parseInputs({ crates: "rightkit-old@0.1.0" }), deps({
    root, scratch: tmp("rk-live-scratch-"), clock: clockOf(), exec: cargoFake([]),
    fetchText: registryFetch({ "rightkit-old": indexLine("0.1.0", { yanked: true }) }).fetchText,
  }));
  assert.deepEqual(yanked.map((r) => [r.result, r.reason]), [["fail", "yanked on crates.io"]]);
  const config = { rust: { "rightkit-http": { featureSets: [["--all-features"], ["--features", "async"], ["--frobnicate"]] } } };
  const calls = [];
  const rows = await runLive(parseInputs({ crates: "rightkit-http@0.3.0" }), deps({
    root, scratch: tmp("rk-live-scratch-"), clock: clockOf(), config, exec: cargoFake(calls),
    fetchText: registryFetch({ "rightkit-http": indexLine("0.3.0", { features: { async: [], gzip: [] } }) }).fetchText,
  }));
  assert.deepEqual(rows.map((r) => [r.result, r.reason]), [
    ["pass", "default features, alone"],
    ["pass", "features --all-features"],
    ["pass", "features --features async"],
    ["left out", "features --frobnicate: --frobnicate is not a row this check runs"],
  ]);
  assert.match(calls.find((c) => /features = \["async", "gzip"\]/.test(c.manifest)).manifest, /rightkit-http = \{ version = "=0\.3\.0", features = \["async", "gzip"\] \}/, "--all-features is every feature the index names");
});

test("npm: a package is installed exactly, its declared files are checked, its exports are imported, and a wrong version is refused", async () => {
  const manifests = {
    "@rightkit/fx": { name: "@rightkit/fx", version: "1.0.0", main: "./dist/index.js", exports: { ".": "./dist/index.js", "./native": "./dist/native.js", "./testing": { development: "./dist/testing.js", default: "./dist/testing.js" } } },
    "@rightkit/bad": { name: "@rightkit/bad", version: "2.0.0", main: "./dist/index.js", exports: { ".": "./dist/index.js", "./gone": "./dist/gone.js" } },
    "@rightkit/skew": { name: "@rightkit/skew", version: "9.9.9", main: "./dist/index.js", exports: { ".": "./dist/index.js" } },
  };
  const calls = [];
  const rows = await runLive(parseInputs({ packages: "@rightkit/fx@1.0.0 @rightkit/bad@2.0.0 @rightkit/skew@2.0.0" }), deps({
    root: fixtureRoot(), scratch: tmp("rk-live-scratch-"), clock: clockOf(), fetchText: registryFetch({}).fetchText,
    exec: npmFake({
      versions: { "@rightkit/fx": "1.0.0", "@rightkit/bad": "2.0.0", "@rightkit/skew": "2.0.0" },
      manifests,
      files: { "@rightkit/fx": ["dist/index.js", "dist/native.js", "dist/testing.js"], "@rightkit/bad": ["dist/index.js"], "@rightkit/skew": ["dist/index.js"] },
    }, calls),
  }));
  const byName = Object.fromEntries(rows.map((r) => [r.name, r]));
  assert.equal(byName["@rightkit/fx"].result, "pass");
  assert.match(byName["@rightkit/fx"].reason, /2 export\(s\) imported, 0 file\(s\) only looked at, 0 program\(s\) only read; not imported: @rightkit\/fx\/testing \(test-only\)/);
  assert.equal(byName["@rightkit/bad"].result, "fail");
  assert.match(byName["@rightkit/bad"].reason, /missing file\(s\): dist\/gone\.js/, "the missing file is named");
  assert.equal(byName["@rightkit/skew"].result, "fail");
  assert.match(byName["@rightkit/skew"].reason, /installed 9\.9\.9, not 2\.0\.0/);
  const install = calls.find((c) => c.install);
  assert.deepEqual(install.install, ["@rightkit/fx@1.0.0", "@rightkit/bad@2.0.0", "@rightkit/skew@2.0.0"]);
});

test("npm: a package that fails to install together is installed alone, so the one that fails is named and the others are checked", async () => {
  const manifests = { "@rightkit/fx": { name: "@rightkit/fx", version: "1.0.0", main: "./dist/index.js", exports: { ".": "./dist/index.js" } }, "@rightkit/bad": { name: "@rightkit/bad", version: "2.0.0", main: "./dist/index.js", exports: { ".": "./dist/index.js" } } };
  const rows = await runLive(parseInputs({ packages: "@rightkit/fx@1.0.0 @rightkit/bad@2.0.0" }), deps({
    root: fixtureRoot(), scratch: tmp("rk-live-scratch-"), clock: clockOf(), fetchText: registryFetch({}).fetchText,
    exec: npmFake({ versions: { "@rightkit/fx": "1.0.0", "@rightkit/bad": "2.0.0" }, manifests, files: { "@rightkit/fx": ["dist/index.js"], "@rightkit/bad": ["dist/index.js"] }, installFails: ["@rightkit/bad"] }, []),
  }));
  const byName = Object.fromEntries(rows.map((r) => [r.name, r]));
  assert.equal(byName["@rightkit/fx"].result, "pass");
  assert.equal(byName["@rightkit/bad"].result, "fail");
  assert.match(byName["@rightkit/bad"].reason, /npm install failed: ERESOLVE @rightkit\/bad/);
});

test("npm: an export that does not import is red with its name; a version npm never shows is red after five minutes", async () => {
  const manifests = { "@rightkit/fx": { name: "@rightkit/fx", version: "1.0.0", main: "./dist/index.js", exports: { ".": "./dist/index.js", "./native": "./dist/native.js" } } };
  const broken = await runLive(parseInputs({ packages: "@rightkit/fx@1.0.0" }), deps({
    root: fixtureRoot(), scratch: tmp("rk-live-scratch-"), clock: clockOf(), fetchText: registryFetch({}).fetchText,
    exec: npmFake({ versions: { "@rightkit/fx": "1.0.0" }, manifests, files: { "@rightkit/fx": ["dist/index.js", "dist/native.js"] }, brokenExports: ["@rightkit/fx/native"] }, []),
  }));
  assert.equal(broken[0].result, "fail");
  assert.match(broken[0].reason, /import of @rightkit\/fx\/native failed: Cannot find module/);
  const clock = clockOf();
  const never = await runLive(parseInputs({ packages: "@rightkit/new@3.0.0" }), deps({
    root: fixtureRoot(), scratch: tmp("rk-live-scratch-"), clock, fetchText: registryFetch({}).fetchText, exec: npmFake({ versions: {} }, []),
  }));
  assert.deepEqual(never.map((r) => [r.result, r.reason]), [["fail", "not on npm after 5 minutes"]]);
  assert.equal(clock.now(), FIVE_MINUTES);
});

test("the table names every row by its kind, version, result and reason", () => {
  const table = renderTable([{ kind: "crate", name: "rightkit-fs", version: "0.1.2", result: "pass", reason: "default features" }]);
  assert.match(table, /^\| name \| version \| result \| reason \|/);
  assert.match(table, /\| rightkit-fs \| 0\.1\.2 \| pass \| default features \|/);
});

// ---- each function the audit found unnoticed: one test per behaviour, the one that breaks changes its answer ----

test("the index: a blank line is skipped, and the version's yanked flag is read", () => {
  assert.deepEqual(findVersion(`\n${indexLine("1.0.0")}\n\n${indexLine("1.1.0", { yanked: true })}\n`, "1.1.0"), { yanked: true, features: [] });
});

test("the consumer manifest is unpublished, with its own workspace and one exact pin", () => {
  assert.equal(cargoManifest([{ name: "rightkit-fs", version: "0.1.2" }]), '[package]\nname = "live-consumer"\nversion = "0.0.0"\nedition = "2021"\npublish = false\n\n[workspace]\n\n[dependencies]\nrightkit-fs = { version = "=0.1.2" }\n');
});

test("the import check: a spec that imports prints ok, and a spec that does not prints its message's first line, not the error's string", () => {
  const dir = tmp("rk-live-import-");
  fs.writeFileSync(path.join(dir, "check.mjs"), importCheckSource(["node:path", "rightkit-no-such-package-zz"]));
  const run = spawnSync(process.execPath, [path.join(dir, "check.mjs")], { encoding: "utf8" });
  const [ok, broken] = run.stdout.trim().split("\n").filter((line) => line.startsWith("{")).map((line) => JSON.parse(line));
  assert.deepEqual(ok, { spec: "node:path", ok: true });
  assert.equal(broken.spec, "rightkit-no-such-package-zz");
  assert.equal(broken.ok, false);
  assert.match(broken.error, /^Cannot find (?:package|module)/);
  assert.doesNotMatch(broken.error, /^Error/, "the message, not the error's string");
});

// A package whose module imports its own style sheet, as the markdown editor and the document workspace do.
function assetPackage({ block = 'import "./ProtectedBlock.css";\nexport const block = "ok";\n', css = "p { color: red; }\n" } = {}) {
  const dir = tmp("rk-live-assets-");
  const pkg = path.join(dir, "node_modules", "@rightkit", "md");
  fs.mkdirSync(path.join(pkg, "dist"), { recursive: true });
  fs.writeFileSync(path.join(pkg, "package.json"), JSON.stringify({ name: "@rightkit/md", version: "1.0.0", type: "module", exports: { ".": "./dist/index.js" } }));
  fs.writeFileSync(path.join(pkg, "dist", "index.js"), 'export { block } from "./ProtectedBlock.js";\n');
  fs.writeFileSync(path.join(pkg, "dist", "ProtectedBlock.js"), block);
  if (css !== null) fs.writeFileSync(path.join(pkg, "dist", "ProtectedBlock.css"), css);
  return { dir, pkg, manifest: JSON.parse(fs.readFileSync(path.join(pkg, "package.json"), "utf8")) };
}

/** The import check written and run by node in the package's folder, as the check runs it: the process, the surface and the problems. */
function runImportCheck({ dir, pkg, manifest }) {
  const file = path.join(dir, "check.mjs");
  fs.writeFileSync(file, importCheckSource([manifest.name]));
  const run = spawnSync(process.execPath, [file], { cwd: dir, encoding: "utf8" });
  const surface = npmSurface(manifest, (rel) => sizeOf(path.join(pkg, rel)));
  return { run, surface, problems: judgeSurface(surface, run.stdout, []) };
}

test("the import check takes a style sheet a package imports from its own module as a bundler does: an empty module, counted in the summary", () => {
  const { run, surface, problems } = runImportCheck(assetPackage());
  assert.equal(run.status, 0, run.stderr);
  assert.deepEqual(run.stdout.trim().split("\n"), ['{"spec":"@rightkit/md","ok":true}', "assets: 1"]);
  assert.deepEqual(problems, []);
  assert.equal(assetsOf(run.stdout), 1);
  assert.equal(surfaceSummary(surface, assetsOf(run.stdout)), "1 export(s) imported, 0 file(s) only looked at, 0 program(s) only read, 1 style sheet or asset file(s) taken as assets");
});

test("the import check: a style sheet a package imports that is missing is red, and the error names it", () => {
  const { run, problems } = runImportCheck(assetPackage({ css: null }));
  assert.equal(run.status, 0, run.stderr);
  assert.equal(problems.length, 1);
  assert.match(problems[0], /^import of @rightkit\/md failed: .*ProtectedBlock\.css/);
});

test("the import check: a style sheet a package imports that is empty is red, and the error names it", () => {
  const { problems } = runImportCheck(assetPackage({ css: "" }));
  assert.equal(problems.length, 1);
  assert.match(problems[0], /^import of @rightkit\/md failed: asset ProtectedBlock\.css is empty$/);
});

test("the import check: a wrong export of a style sheet and a syntax error in a module stay red, each with its message", () => {
  const wrong = runImportCheck(assetPackage({ block: 'import { nope } from "./ProtectedBlock.css";\nexport const block = nope;\n' }));
  assert.match(wrong.problems.join("\n"), /does not provide an export named 'nope'/);
  const broken = runImportCheck(assetPackage({ block: "export const block = ;\n" }));
  assert.match(broken.problems.join("\n"), /Unexpected token/);
});

test("the asset hook: a missing or empty style sheet throws and names it; a present one is answered as an empty module and counted; any other module goes to Node", () => {
  let hook = null;
  const taken = registerAssetHook((hooks) => { hook = hooks; });
  const dir = tmp("rk-live-hook-");
  const url = (name) => pathToFileURL(path.join(dir, name)).href;
  fs.writeFileSync(path.join(dir, "site.css"), "p {}\n");
  fs.writeFileSync(path.join(dir, "empty.svg"), "");
  fs.writeFileSync(path.join(dir, "index.js"), "export {};\n");
  const refused = () => { throw new Error("nextLoad must not run for an asset"); };
  assert.deepEqual(hook.load(url("site.css"), {}, refused), { format: "module", source: 'export default "";\n', shortCircuit: true });
  assert.throws(() => hook.load(url("gone.woff2"), {}, refused), /asset gone\.woff2 is missing/);
  assert.throws(() => hook.load(url("empty.svg"), {}, refused), /asset empty\.svg is empty/);
  const passed = [];
  const next = (u) => { passed.push(u); return { format: "module", source: "", shortCircuit: true }; };
  hook.load(url("index.js"), {}, next);
  hook.load("node:path", {}, next);
  assert.deepEqual(passed, [url("index.js"), "node:path"]);
  assert.deepEqual(taken, { count: 1, files: ["site.css"] });
});

test("the asset count is read from the assets line; a check that printed none gives null", () => {
  assert.equal(assetsOf('{"spec":"x","ok":true}\nassets: 3\n'), 3);
  assert.equal(assetsOf('{"spec":"x","ok":true}\n'), null);
});

test("the crates.io index: an answer other than 200 or 404 is red at once, with its status", async () => {
  const root = fixtureRoot();
  const scratch = tmp("rk-live-scratch-");
  const clock = clockOf();
  const fetchText = async () => ({ status: 500, text: "" });
  const rows = await runLive(parseInputs({ crates: "rightkit-fs@0.1.2" }), deps({ root, scratch, fetchText, exec: cargoFake([]), clock }));
  assert.deepEqual(rows.map((r) => [r.result, r.reason]), [["fail", "the crates.io index answered HTTP 500 for rightkit-fs"]]);
  assert.equal(clock.now(), 0, "it is not asked again for five minutes");
});

test("npm view: a failure that is not a missing version is red at once, with its output", async () => {
  const root = fixtureRoot();
  const scratch = tmp("rk-live-scratch-");
  const clock = clockOf();
  const exec = () => ({ status: 1, output: "npm ERR! network 1.0.0 unreachable" });
  const rows = await runLive(parseInputs({ packages: "@rightkit/fx@1.0.0" }), deps({ root, scratch, fetchText: registryFetch({}).fetchText, exec, clock }));
  assert.deepEqual(rows.map((r) => [r.result, r.reason]), [["fail", "npm view @rightkit/fx@1.0.0 failed: npm ERR! network 1.0.0 unreachable"]]);
  assert.equal(clock.now(), 0);
});

test("npm: when no package is on npm, nothing is installed", async () => {
  const root = fixtureRoot();
  const scratch = tmp("rk-live-scratch-");
  const clock = clockOf();
  const calls = [];
  const rows = await runLive(parseInputs({ packages: "@rightkit/none@1.0.0" }), deps({ root, scratch, fetchText: registryFetch({}).fetchText, exec: npmFake({ versions: {} }, calls), clock }));
  assert.deepEqual(rows.map((r) => r.reason), ["not on npm after 5 minutes"]);
  assert.deepEqual(calls.filter((c) => c.install), [], "no install is run");
});

test("npm: the install runs in a private consumer folder; a package not in the folder, a missing stylesheet and an empty one are each red", async () => {
  const root = fixtureRoot();
  const scratch = tmp("rk-live-scratch-");
  const clock = clockOf();
  const calls = [];
  const surface = (name) => ({ name, version: "1.0.0", main: "./dist/index.js", exports: { ".": "./dist/index.js", "./styles.css": "./dist/styles.css" } });
  const versions = { "@rightkit/gone": "1.0.0", "@rightkit/bare": "1.0.0", "@rightkit/silent": "1.0.0" };
  const manifests = { "@rightkit/gone": surface("@rightkit/gone"), "@rightkit/bare": surface("@rightkit/bare"), "@rightkit/silent": surface("@rightkit/silent") };
  const files = { "@rightkit/gone": ["dist/index.js"], "@rightkit/bare": ["dist/index.js", "dist/styles.css"], "@rightkit/silent": ["dist/index.js"] };
  const exec = npmFake({ versions, manifests, files, silent: ["@rightkit/silent"] }, calls);
  const rows = await runLive(parseInputs({ packages: "@rightkit/gone@1.0.0 @rightkit/bare@1.0.0 @rightkit/silent@1.0.0" }), deps({ root, scratch, fetchText: registryFetch({}).fetchText, exec, clock }));
  assert.deepEqual(rows.map((r) => [r.name, r.result, r.reason]), [
    ["@rightkit/gone", "fail", "missing file(s): dist/styles.css"],
    ["@rightkit/bare", "fail", "empty file(s): dist/styles.css"],
    ["@rightkit/silent", "fail", "not in the installed folder"],
  ]);
  assert.equal(fs.readFileSync(path.join(scratch, "npm", "together", "package.json"), "utf8"), '{"name":"live-consumer","version":"0.0.0","private":true}');
});

test("the optional peers of a package are those it marks optional, each with its range", () => {
  assert.deepEqual(optionalPeers({ peerDependencies: { react: ">=18 <21", "@x/y": "*", z: "1" }, peerDependenciesMeta: { react: { optional: true }, z: { optional: false } } }), { react: ">=18 <21" });
  assert.deepEqual(optionalPeers({ name: "a" }), {});
});

test("the registry read: the body of a 200 answer, and no text for any other", async () => {
  const server = http.createServer((req, res) => {
    if (req.url === "/ok") { res.writeHead(200); res.end("index-body"); } else { res.writeHead(404); res.end("gone-body"); }
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  const base = `http://127.0.0.1:${server.address().port}`;
  try {
    assert.deepEqual(await realFetchText(`${base}/ok`), { status: 200, text: "index-body" });
    assert.deepEqual(await realFetchText(`${base}/missing`), { status: 404, text: "" });
  } finally {
    server.close();
  }
});

test("the real run of a command: no shell, its status, and its stdout then its stderr", () => {
  const code = "console.log(process.argv.at(-1)); console.error('err'); process.exit(3);";
  const run = realExec(process.execPath, ["-e", code, "$(echo hi)"]);
  assert.equal(run.status, 3);
  assert.equal(run.output, "$(echo hi)\nerr\n");
});

test("verdict: pass, left out and fail are counted apart; a crate with only left-out rows is red, and only it", () => {
  const row = (kind, name, result) => ({ kind, name, version: "1", result, reason: "" });
  assert.deepEqual(verdict([row("crate", "a", "pass"), row("package", "p", "pass")]), { ok: true, line: "2 pass, 0 left out, 0 fail", allLeft: [] });
  const failed = verdict([row("crate", "a", "fail")]);
  assert.equal(failed.ok, false);
  assert.equal(failed.line, "0 pass, 0 left out, 1 fail");
  assert.deepEqual(verdict([row("crate", "a", "left out"), row("crate", "b", "pass")]), { ok: false, line: "1 pass, 1 left out, 0 fail", allLeft: ["a"] });
});

test("main: an empty SYSTEM is linux, the scratch folder is made in RUNNER_TEMP, and the summary names the system", async () => {
  const runnerTemp = tmp("rk-live-runner-");
  const summary = path.join(runnerTemp, "summary.md");
  const clock = clockOf();
  const cargo = cargoFake([]);
  const exec = (command, args, opts) => (command === "cargo" ? cargo(command, args, opts) : { status: 0, output: "" });
  const ok = await main({ CRATES: "rightkit-fs@0.1.2", PACKAGES: "", SYSTEM: "", RUNNER_TEMP: runnerTemp, GITHUB_STEP_SUMMARY: summary }, () => {}, {
    exec, fetchText: registryFetch({ "rightkit-fs": indexLine("0.1.2") }).fetchText, sleep: clock.sleep, now: clock.now,
  });
  assert.equal(ok, true);
  assert.ok(fs.readdirSync(runnerTemp).some((name) => name.startsWith("live-consumer-")), "the scratch folder is in RUNNER_TEMP");
  assert.match(fs.readFileSync(summary, "utf8"), /^## Live consumer check \(linux\)/);
});

test("main: a scratch folder inside the checkout is refused, and the folder it made there is removed", async () => {
  const inside = path.join(ROOT, "crates");
  const before = new Set(fs.readdirSync(inside));
  const clock = clockOf();
  try {
    await assert.rejects(main({ CRATES: "rightkit-fs@0.1.2", PACKAGES: "", RUNNER_TEMP: inside }, () => {}, {
      exec: (command, args, opts) => (command === "cargo" ? cargoFake([])(command, args, opts) : { status: 0, output: "" }),
      fetchText: registryFetch({ "rightkit-fs": indexLine("0.1.2") }).fetchText, sleep: clock.sleep, now: clock.now,
    }), /the scratch folder is inside the checkout/);
  } finally {
    for (const name of fs.readdirSync(inside)) if (!before.has(name)) fs.rmSync(path.join(inside, name), { recursive: true, force: true });
  }
});

test("the command exits 1 and names the reason when the run cannot start", () => {
  const script = fileURLToPath(new URL("./live-consumer.mjs", import.meta.url));
  const run = spawnSync(process.execPath, [script], { encoding: "utf8", env: { ...process.env, CRATES: "rightkit-fs@0.1.2", PACKAGES: "", SYSTEM: "bogus" } });
  assert.equal(run.status, 1);
  assert.match(run.stderr, /^live-consumer: system must be linux, macos or windows, not "bogus"/);
});

after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
