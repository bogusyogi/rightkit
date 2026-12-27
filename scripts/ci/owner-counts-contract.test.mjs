// The owner workflows: the raw quoting of their titles, the packed npm archive installed before it is published, a check's count of the
// tests that ran, a crate with no linux, the systems of an npm check, the known-red entries, and the live-name rule of new names.
// Each is asserted on the real files, then each mutation of it must fail that assertion.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { checkJobName } from "./publish-npm-proof.mjs";
import { parseYaml } from "./workflow-yaml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const read = (rel) => fs.readFileSync(path.join(ROOT, rel), "utf8");
const load = (file) => parseYaml(read(`.github/workflows/${file}`));
const npm = () => load("publish-npm-owner.yml");
const crate = () => load("publish-crate-owner.yml");
const stepsOf = (job) => job.steps ?? [];
const named = (job, name) => stepsOf(job).filter((s) => s.name === name);
const one = (job, name) => { const found = named(job, name); assert.equal(found.length, 1, `one step named "${name}"`); return found[0]; };
const byId = (job, id) => { const found = stepsOf(job).filter((s) => s.id === id); assert.equal(found.length, 1, `one step with id "${id}"`); return found[0]; };
const indexOf = (job, pred) => stepsOf(job).findIndex(pred);
/** The replacement a mutation makes; a text that does not hold `from` is a broken mutation, not a passing one. */
const replaced = (text, from, to) => {
  assert.ok(String(text).includes(from), `the mutation's text is not in the workflow: ${from}`);
  return String(text).replace(from, to);
};

// ---- the raw text: a title must be quoted -------------------------------------------------------------------------------------------

const WORKFLOWS = ["publish-crate-owner.yml", "publish-npm-owner.yml", "check-live-consumer.yml"];
const PINNED_COMMENT = /\s#\s*v\d[\w.]*\s*$/; // the pinned action's version, as in `uses: actions/...@<sha> # v7.0.0`: a comment on purpose
const KEY_LINE = /^(\s*)(?:- +)?[A-Za-z_][\w-]*:(?: +(.*))?$/;

/** The plain (unquoted) values of a workflow that YAML reads wrongly: ": " starts a mapping, and " #" starts a comment that cuts the value. */
export function plainHazards(raw) {
  const found = [];
  let block = -1;
  raw.split("\n").forEach((line, i) => {
    const indent = line.length - line.trimStart().length;
    if (block >= 0) {
      if (line.trim() === "" || indent > block) return;
      block = -1;
    }
    if (line.trim() === "" || line.trimStart().startsWith("#")) return;
    const match = KEY_LINE.exec(line);
    if (!match) return;
    const value = (match[2] ?? "").trim();
    if (/^[|>][-+0-9]*$/.test(value)) { block = indent; return; }
    if (value === "" || /^["'[{#]/.test(value)) return;
    const comment = /\s#/.test(value) && !PINNED_COMMENT.test(value);
    if (value.includes(": ") || comment) found.push(`line ${i + 1}: ${line.trim()}`);
  });
  return found;
}

test("the three workflows: no plain scalar holds ': ' or ' #' outside a block scalar, so every title is quoted", () => {
  for (const file of WORKFLOWS) assert.deepEqual(plainHazards(read(`.github/workflows/${file}`)), [], file);
});

test("mutation (quotes): a run title with its quotes taken away is red, in each of the three workflows", () => {
  for (const file of WORKFLOWS) {
    const raw = read(`.github/workflows/${file}`);
    const unquoted = raw.replace(/^run-name: "(.*)"$/m, "run-name: $1");
    assert.notEqual(unquoted, raw, `${file}: the title is quoted`);
    assert.notDeepEqual(plainHazards(unquoted), [], `${file}: the unquoted title is named`);
  }
});

test("mutation (pinned comment): a plain value with a comment that is not a pinned version is red", () => {
  assert.deepEqual(plainHazards("      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.0\n"), []);
  assert.notDeepEqual(plainHazards("        run: pnpm test # the suite\n"), []);
});

// ---- a crate with no linux is packed without building, and a publication does not ask for linux -----------------------------------

const LINUX_LIBS = "Install the Linux system libraries RightKit crates build against";
const CHROME = "Put the pinned Chrome for Testing in place for a crate whose tests drive it";
const LINT = "Lint and test the crate";
const NO_LINUX = "A crate with no linux is not linted or tested on linux";
const PACK = "Package the crate once and check the archive against registry dependencies";
const PLAN = "Every crate is publishable and checked on this system";

function assertCrateLinux(doc) {
  const { plan, publish } = doc.jobs;
  assert.equal(one(publish, LINUX_LIBS).if, "${{ matrix.linux }}", "the libraries the packing builds against run on linux only");
  // The publishing job tests nothing: the plan's proof of this very code, from the check, stands for it.
  for (const name of [LINT, CHROME, NO_LINUX]) assert.equal(named(publish, name).length, 0, `the publishing job has no "${name}" step`);
  for (const step of stepsOf(publish)) assert.doesNotMatch(String(step.run ?? ""), /cargo (?:test|clippy|build|doc)\b|provision-chrome|run-rows/, `the publishing job runs no test, lint or build: "${step.name}"`);
  const pack = one(publish, PACK);
  assert.equal(pack.env?.LINUX, "${{ matrix.linux }}", "the package step knows whether its crate has linux");
  assert.match(String(pack.run), /if \[ "\$LINUX" = true \]; then\n\s*cargo package --locked --manifest-path/, "a crate with linux is packed and checked");
  assert.match(String(pack.run), /cargo package --locked --no-verify --manifest-path/, "a crate with no linux is packed without building");
  const crates = one(plan, PLAN);
  assert.match(crates.run, /index\("linux"\) != null' <<< "\$systems" >\/dev\/null \|\| linux=false/, "the plan reads whether the crate has linux");
  assert.match(crates.run, /--argjson linux "\$linux"/, "each matrix entry says whether its crate has linux");
  assert.match(crates.run, /is written for no system/, "a publication refuses only a crate written for no system");
  assert.doesNotMatch(crates.run, /CHECK_ONLY" != true \]; then echo "::error::\$crate is not written/, "a publication does not refuse a crate for lacking the runner's system");
  // A run started again after it stopped halfway: a crate whose index shows the version being published goes on under new_names too.
  assert.match(crates.run, /shows=false/);
  assert.match(crates.run, /takes only names never published \(or this version, \$version\)\. To publish \$crate, start the crates that are not new in a run of their own, with new_names=false/);
}

test("the crate publication: linux steps run on linux only, a crate with no linux is packed without building, and new names accept the version live", () => {
  assertCrateLinux(crate());
});

const CRATE_MUTATIONS = [
  ["the publishing job runs the lint again", (d) => { d.jobs.publish.steps.push({ name: LINT, if: "${{ matrix.linux }}", run: 'node scripts/ci/run-rows.mjs "$CRATE" linux' }); }],
  ["the linux libraries run on every crate", (d) => { one(d.jobs.publish, LINUX_LIBS).if = undefined; }],
  ["the publishing job runs clippy", (d) => { d.jobs.publish.steps.push({ name: "Clippy again", if: "${{ matrix.linux }}", run: "cargo clippy --locked --all-targets -- -D warnings" }); }],
  ["the publishing job runs the Chrome step again", (d) => { d.jobs.publish.steps.push({ name: CHROME, run: "node scripts/ci/provision-chrome.mjs" }); }],
  ["the package step does not know its crate's linux", (d) => { delete one(d.jobs.publish, PACK).env.LINUX; }],
  ["a crate with no linux is packed with its verification", (d) => { const p = one(d.jobs.publish, PACK); p.run = replaced(p.run, "cargo package --locked --no-verify --manifest-path", "cargo package --locked --manifest-path"); }],
  ["a publication refuses a crate for lacking the runner's system again", (d) => {
    const p = one(d.jobs.plan, PLAN);
    p.run = replaced(p.run, `jq -e 'length > 0' <<< "$systems" >/dev/null || { echo "::error::$crate is written for no system"; exit 1; }`, `jq -e --arg s linux 'index($s) != null' <<< "$systems" >/dev/null || { echo "::error::$crate is not written for linux"; exit 1; }`);
  }],
  ["the plan does not read whether the crate has linux", (d) => { const p = one(d.jobs.plan, PLAN); p.run = replaced(p.run, "|| linux=false", "|| true"); }],
  ["new names refuse a live crate whatever its version", (d) => { const p = one(d.jobs.plan, PLAN); p.run = replaced(p.run, "shows=false", "shows=true"); }],
];

for (const [label, mutate] of CRATE_MUTATIONS) {
  test(`mutation (crate linux): ${label} is red`, () => {
    const doc = crate();
    mutate(doc);
    assert.throws(() => assertCrateLinux(doc), assert.AssertionError);
  });
}

// ---- a check counts the tests that ran ------------------------------------------------------------------------------------------------

const COUNT_NPM = 'node scripts/ci/test-count.mjs npm "$PACKAGE" "$RUNNER_TEMP/test.log"';
const CONSUMER = "Install the packed archive from an empty folder and import its exports";
const PUBLISH = "Publish with provenance and read it back";
const NPM_PACK = "Build and pack the package at this commit";
const REPORT = "Report the checks that were red";
const PUBLISH_INSTALL = 'node scripts/ci/packed-consumer.mjs publish "$RUNNER_TEMP/packed/package.tgz" "$RUNNER_TEMP/consumer-publish"';
const CHECK_INSTALL = 'node scripts/ci/packed-consumer.mjs check "$RUNNER_TEMP/packed/package.tgz" "$RUNNER_TEMP/consumer-check"';

function assertNpmCounts(doc) {
  const { publish, check } = doc.jobs;
  const install = one(publish, CONSUMER);
  assert.equal(install.run, PUBLISH_INSTALL, "the very archive is installed and its exports imported");
  assert.equal(install["continue-on-error"], undefined, "a dependency that is not live stops the publication");
  assert.equal(install.if, undefined, "no condition skips the install");
  assert.ok(indexOf(publish, (s) => s.name === NPM_PACK) < indexOf(publish, (s) => s === install), "the install follows the pack that makes the archive");
  assert.ok(indexOf(publish, (s) => s === install) < indexOf(publish, (s) => s.name === PUBLISH), "the install comes before npm publish");
  const consumer = byId(check, "consumer");
  assert.equal(String(consumer["continue-on-error"]), "true", "a check reports the install and goes on");
  assert.equal(consumer.if, "${{ steps.pack.outcome == 'success' }}", "the install follows a pack that succeeded");
  assert.equal(consumer.run, CHECK_INSTALL, "the check takes a neighbour that is not live from the workspace");
  const test1 = byId(check, "test");
  assert.match(String(test1.run), /set -o pipefail/, "the test's status is its pipe's status");
  assert.match(String(test1.run), /tee "\$RUNNER_TEMP\/test\.log"/, "the test output is kept for the count");
  const count = byId(check, "tests-ran");
  assert.ok(String(count.run).includes(COUNT_NPM), "the check counts the tests that ran, by test-count's npm command");
  assert.match(String(count.run), /allowed-no-test/, "a package with no test script says so instead of counting");
  assert.equal(String(count["continue-on-error"]), "true", "the report reads the count's outcome");
  assert.ok(indexOf(check, (s) => s === count) > indexOf(check, (s) => s === test1), "the count follows the test");
  const report = one(check, REPORT);
  assert.equal(report.env.CONSUMER, "${{ steps.consumer.outcome }}", "a failed install is named by the report");
  assert.equal(report.env.TESTS_RAN, "${{ steps.tests-ran.outcome }}", "a failed count is named by the report");
  assert.match(report.run, /"consumer:\$CONSUMER"/);
  assert.match(report.run, /"tests-ran:\$TESTS_RAN"/);
}

test("the npm workflow installs the packed archive before npm publish, and a check counts its tests", () => assertNpmCounts(npm()));

// The rows and their count live in run-rows.mjs, which the check's lint step runs: the counting is asserted on that source.
const RUN_ROWS = new URL("../../scripts/ci/run-rows.mjs", import.meta.url);
function assertCrateCounts(source) {
  assert.match(source, /testOutput\.push\(result\.output\)/, "the output of each test row is kept");
  assert.match(source, /fs\.writeFileSync\(file, text\)/, "the kept output is written for the count");
  assert.ok(source.includes('"test-count.mjs"), "crate", crate, system, file]'), "a full run counts its tests with test-count.mjs");
  assert.match(source, /const only = onlyOf\(env\);\n\s*const countTests = only \? null :/, "a run of named tests is not counted");
  assert.ok(source.includes('if (status !== 0) reds.push("no test ran");'), "a count that is red makes the run red");
  assert.ok(one(check(), LINT).run.includes("node scripts/ci/run-rows.mjs"), "the check's lint runs the rows through run-rows.mjs");
}
const check = () => crate().jobs.check;

test("the crate check counts the tests that ran over its rows, and a full run with none is red", () => assertCrateCounts(fs.readFileSync(RUN_ROWS, "utf8")));

const NPM_MUTATIONS = [
  ["the install comes after npm publish", (d) => { const steps = stepsOf(d.jobs.publish); const [s] = steps.splice(steps.findIndex((x) => x.name === CONSUMER), 1); steps.push(s); d.jobs.publish.steps = steps; }],
  ["the install is dropped from the publish job", (d) => { d.jobs.publish.steps = stepsOf(d.jobs.publish).filter((s) => s.name !== CONSUMER); }],
  ["a dependency that is not live does not stop the publication", (d) => { one(d.jobs.publish, CONSUMER)["continue-on-error"] = "true"; }],
  ["the install is skipped by a condition", (d) => { one(d.jobs.publish, CONSUMER).if = "${{ always() }}"; }],
  ["the publish installs a different archive", (d) => { const i = one(d.jobs.publish, CONSUMER); i.run = replaced(i.run, '"$RUNNER_TEMP/packed/package.tgz"', '"$RUNNER_TEMP/other.tgz"'); }],
  ["the check's install does not follow the pack", (d) => { byId(d.jobs.check, "consumer").if = undefined; }],
  ["the check drops its count", (d) => { d.jobs.check.steps = stepsOf(d.jobs.check).filter((s) => s.id !== "tests-ran"); }],
  ["the count is not in the report", (d) => { const r = one(d.jobs.check, REPORT); r.run = replaced(r.run, '"tests-ran:$TESTS_RAN"', '""'); }],
  ["the test output is not kept", (d) => { const t = byId(d.jobs.check, "test"); t.run = replaced(t.run, 'tee "$RUNNER_TEMP/test.log"', "cat > /dev/null"); }],
  ["the test status is not the pipe's", (d) => { const t = byId(d.jobs.check, "test"); t.run = replaced(t.run, "set -o pipefail\n", ""); }],
];
const CRATE_COUNT_MUTATIONS = [
  ["the count is not run", (s) => replaced(s, '"test-count.mjs"), "crate", crate, system, file]', '"echo"]')],
  ["the output of the rows is not kept", (s) => replaced(s, "testOutput.push(result.output);", "")],
  ["a run with no test is not red", (s) => replaced(s, 'if (status !== 0) reds.push("no test ran");', "")],
];

for (const [label, mutate] of NPM_MUTATIONS) {
  test(`mutation (npm counts): ${label} is red`, () => {
    const doc = npm();
    mutate(doc);
    assert.throws(() => assertNpmCounts(doc), assert.AssertionError);
  });
}
for (const [label, mutate] of CRATE_COUNT_MUTATIONS) {
  test(`mutation (crate counts): ${label} is red`, () => {
    const source = mutate(fs.readFileSync(RUN_ROWS, "utf8"));
    assert.throws(() => assertCrateCounts(source), assert.AssertionError);
  });
}

// ---- the npm check on each system, and its pinned siblings -----------------------------------------------------------------------------

function assertNpmSystemsReal(doc) {
  const input = doc.on.workflow_dispatch.inputs.system;
  assert.ok(input, "a system input");
  assert.equal(input.type, "choice");
  assert.deepEqual(input.options, ["linux", "macos", "windows"]);
  assert.equal(String(input.default), "linux");
  const { publish, check } = doc.jobs;
  assert.equal(check.name, "check (${{ inputs.package }}${{ inputs.system != 'linux' && format(', {0}', inputs.system) || '' }})", "linux keeps its name; another system is named in it");
  assert.equal(check["runs-on"], "${{ inputs.system == 'linux' && 'ubuntu-24.04' || inputs.system == 'macos' && inputs.mac_runner || 'windows-2025' }}", "each system runs on its own runner; the Mac runner comes from its input");
  const macRunner = doc.on.workflow_dispatch.inputs.mac_runner;
  assert.equal(macRunner.type, "choice");
  assert.deepEqual(macRunner.options, ["macos-15", "macos-26"], "the Mac runner's choices");
  assert.equal(String(macRunner.default), "macos-26", "the Mac runner's default");
  assert.equal(one(check, "Check the inputs").run.includes('[[ "$SYSTEM" =~ ^(linux|macos|windows)$ ]]'), true, "the check names a system it does not know");
  assert.equal(one(publish, "Check the inputs").run.includes('[ "$SYSTEM" = linux ]'), true, "a publication is linux only");
  assert.equal(byId(check, "pack").env.PINS_CHECK, "true", "a check names the pinned siblings that npm does not hold, and goes on");
  assert.equal(one(publish, "Build and pack the package at this commit").env?.PINS_CHECK, undefined, "a publication stays strict about its pins");
}

test("the npm check takes a system: linux keeps its job name, another system is named, and a check goes on past pins not yet published", () => {
  assertNpmSystemsReal(npm());
});

const PACK_SH = "scripts/ci/pack-npm.sh";
// The pins step: a check runs it in its own branch; a publication stays strict. Point 6: a check goes on only past the answer "not published
// yet" (the pin problems that npm does not hold); any other pin problem, or a failure with no named problem, is red.
function assertPackPins(text) {
  assert.match(text, /if \[ "\$\{PINS_CHECK:-\}" = true \]; then/, "a check runs the pins step in its own branch");
  assert.match(text, /else\n\s*node scripts\/ci\/publish-pins\.mjs "\$name"\n\s*fi/, "a publication stays strict");
  assert.ok(!/publish-pins\.mjs "\$name" \|\| echo/.test(text), "no pin failure is hidden by || echo");
  assert.ok(text.includes("grep -v 'which npm does not hold'"), "only the answer not published yet goes on");
  assert.ok(text.includes("a pin problem other than not published yet"), "any other pin problem is red");
}
test("pack-npm.sh: the pins step is strict unless a check says PINS_CHECK", () => assertPackPins(read(PACK_SH)));

const NPM_SYSTEM_MUTATIONS = [
  ["the check has no system input", (d) => { delete d.on.workflow_dispatch.inputs.system; }],
  ["the check names no system", (d) => { d.jobs.check.name = "check (${{ inputs.package }})"; }],
  ["the check runs on linux only", (d) => { d.jobs.check["runs-on"] = "ubuntu-24.04"; }],
  ["the check does not say its pins are expected", (d) => { delete byId(d.jobs.check, "pack").env.PINS_CHECK; }],
  ["a publication takes another system", (d) => { const i = one(d.jobs.publish, "Check the inputs"); i.run = replaced(i.run, '[ "$SYSTEM" = linux ]', "true"); }],
];
for (const [label, mutate] of NPM_SYSTEM_MUTATIONS) {
  test(`mutation (npm systems): ${label} is red`, () => {
    const doc = npm();
    mutate(doc);
    assert.throws(() => assertNpmSystemsReal(doc), assert.AssertionError);
  });
}
test("mutation (pins): a check that stops at a pin not yet published is red", () => {
  const text = read(PACK_SH);
  assert.throws(() => assertPackPins(replaced(text, '"${PINS_CHECK:-}" = true', '"${PINS_CHECK:-}" = never')), assert.AssertionError);
  assert.throws(() => assertPackPins(replaced(text, "pins=0\n", "pins=0\n  node scripts/ci/publish-pins.mjs \"$name\" || echo hidden\n")), assert.AssertionError);
});

// ---- the proof reads ci/known-red.json and asks every system -------------------------------------------------------------------------

test("the npm check job names are the owner's: linux as before, another system in brackets", () => {
  assert.equal(checkJobName("packages/fx"), "check (packages/fx)");
  assert.equal(checkJobName("packages/fx", "macos"), "check (packages/fx, macos)");
  assert.equal(checkJobName("packages/fx", "windows"), "check (packages/fx, windows)");
  assert.throws(() => checkJobName("packages/fx", "solaris"), /unknown system/);
});

const PROOF = "scripts/ci/publish-npm-proof.mjs";
function assertProofOrder(src) {
  assert.match(src, /import \{[^}]*\bknownRed\b[^}]*\} from "\.\/publish-batch\.mjs";/, "the proof reads ci/known-red.json through the reader both publishing routes share");
  const known = src.indexOf("knownRed(root, sha, name, { dir: packageDir })");
  const systems = src.indexOf("const systems = given ?? systemsOfPackage(packageDir, root);");
  const loop = src.indexOf("for (const runId of runIds)");
  assert.ok(known > 0, "the known-red entry is read from the commit");
  assert.ok(known < systems && systems < loop, "the known-red entry and the systems are read before any run is asked");
  assert.match(src, /if \(listed\) \{\s*\n\s*const reason = JSON\.parse\(gitFile\(root, sha, "ci\/known-red\.json"\)\)\[listed\.system\]\[listed\.key\];/, "a listed package is refused with the entry's reason");
  assert.match(src, /a publication is refused`\);/);
}
test("the proof reads ci/known-red.json through knownRed, and the systems of the package, before it asks any run", () => assertProofOrder(read(PROOF)));
test("mutation (proof): a proof that skips ci/known-red.json is red", () => {
  assert.throws(() => assertProofOrder(replaced(read(PROOF), "knownRed(root, sha, name, { dir: packageDir })", "knownRed(root, sha, name, { dir: null })")), assert.AssertionError);
});
test("mutation (proof): a proof whose known-red reason is not the entry's is red", () => {
  assert.throws(() => assertProofOrder(replaced(read(PROOF), 'JSON.parse(gitFile(root, sha, "ci/known-red.json"))[listed.system][listed.key]', '"listed"')), assert.AssertionError);
});
test("mutation (proof): a proof that asks linux alone is red", () => {
  assert.throws(() => assertProofOrder(replaced(read(PROOF), "const systems = given ?? systemsOfPackage(packageDir, root);", 'const systems = given ?? ["linux"];')), assert.AssertionError);
});

// ---- the live consumer names a package whose output is not JSON --------------------------------------------------------------------

const LIVE = "scripts/ci/live-consumer.mjs";
function assertJsonNamed(src) {
  assert.match(src, /printed a line that is not JSON: \$\{tail\(text, 200\)\}; first lines of its output: \$\{head\}/, "a bad line names the package and the first lines of the output");
  assert.match(src, /try \{\s*lines\.push\(JSON\.parse\(text\)\);\s*\} catch \{/, "one bad line fails its own package, not the run");
}
test("live consumer: a line that is not JSON names its package and the first lines of the output", () => assertJsonNamed(read(LIVE)));
test("mutation (live consumer): a parse that is not guarded is red", () => {
  assert.throws(() => assertJsonNamed(replaced(read(LIVE), "first lines of its output: ${head}", "its output: ${head}")), assert.AssertionError);
});

// ---- the eleventh round: one run, the proof in the plan, main only, E404 only, left-out rows, pins that name "not published yet" ---------

import { verdict } from "./live-consumer.mjs";
const PACK_SCRIPT = "scripts/ci/pack-npm.sh";
const READER = "scripts/ci/github-read.mjs";
const CRATE_PROOF = "scripts/ci/publish-proof.mjs";
const NPM_PROOF = "scripts/ci/publish-npm-proof.mjs";

// Point 1: the plan asks publish-batch for one run; a publishing job reads no proof again; point 2: the plan reads every crate's proof once.
function assertPlanProof(text) {
  const wf = parseYaml(text);
  const plan = wf.jobs.plan;
  const publish = wf.jobs.publish;
  assert.match(runOf(plan, "One run for a publication"), /publish-batch\.mjs --one-run "\$COMMIT"/, "the plan asks publish-batch for one run");
  assert.ok(!stepsOf(plan).some((s) => String(s.run ?? "").includes(".batches | length == 1")), "no plan step refuses a publication for having more than one batch");
  assert.ok(String(byId(plan, "proof").run).includes('node scripts/ci/publish-proof.mjs "$COMMIT" "${crates[@]}" -- "${runs[@]}"'), "the plan reads the proof of every crate in one process");
  assert.equal(String(plan.permissions?.actions ?? ""), "read", "the plan may read the runs");
  assert.ok(!stepsOf(publish).some((s) => String(s.run ?? "").includes("publish-proof.mjs")), "a publishing job reads no proof again");
  assert.match(String(one(publish, "The passed checks of this crate, proved by the plan").env?.RUNS ?? ""), /matrix\.runs/, "a publishing job keeps the run ids the plan named");
}
function runOf(job, name) { return String(one(job, name).run ?? ""); }
test("one run and the proof in the plan: the crate workflow asks publish-batch for one run and reads the proof once, in the plan", () => assertPlanProof(read(".github/workflows/publish-crate-owner.yml")));
test("mutation (one run): a plan that splits a publication into batches is red", () => {
  assert.throws(() => assertPlanProof(replaced(read(".github/workflows/publish-crate-owner.yml"), "publish-batch.mjs --one-run", "publish-batch.mjs")), assert.AssertionError);
});
test("mutation (proof in the plan): a publishing job that reads the proof again is red", () => {
  const text = read(".github/workflows/publish-crate-owner.yml");
  const mutated = replaced(text, "\n  publish:\n", "\n  publish:\n");
  const injected = mutated.replace(/(\n  publish:\n[\s\S]*?\n    steps:\n)/, "$1      - run: node scripts/ci/publish-proof.mjs x y\n");
  assert.notEqual(injected, mutated, "the publish job's steps were found");
  assert.throws(() => assertPlanProof(injected), assert.AssertionError);
});
test("mutation (proof in the plan): a plan that reads the proof of each crate on its own is red", () => {
  assert.throws(() => assertPlanProof(replaced(read(".github/workflows/publish-crate-owner.yml"), '-- "${runs[@]}"', '"${runs[@]}"')), assert.AssertionError);
});

// Point 2: the crate and npm proofs read GitHub only through githubGet, which waits out a limit once, or refuses it with its reset time.
function assertGithubRead(proofText, npmText, readerText) {
  assert.match(proofText, /import \{ githubGet \} from "\.\/github-read\.mjs";/, "the crate proof reads GitHub through githubGet");
  assert.match(npmText, /import \{ githubGet \} from "\.\/github-read\.mjs";/, "the npm proof reads GitHub through githubGet");
  assert.match(readerText, /const WAIT_LIMIT_MS = 15 \* 60_000;/, "a limit is waited out only within fifteen minutes");
  assert.match(readerText, /status === 429/, "a 429 is a limit");
  assert.match(readerText, /x-ratelimit-remaining"\) === "0"/, "a 403 with no requests left is a limit");
  assert.match(readerText, /GitHub's hourly limit, resets at \$\{at\}/, "the refusal names the reset time");
  assert.match(readerText, /still limited after the one wait/, "the limit is waited out once, not again");
}
test("the GitHub reads of both proofs go through githubGet, which waits a limit out once", () => assertGithubRead(read(CRATE_PROOF), read(NPM_PROOF), read(READER)));
test("mutation (GitHub limit): a wait of an hour is red", () => {
  assert.throws(() => assertGithubRead(read(CRATE_PROOF), read(NPM_PROOF), replaced(read(READER), "const WAIT_LIMIT_MS = 15 * 60_000;", "const WAIT_LIMIT_MS = 60 * 60_000;")), assert.AssertionError);
});
test("mutation (GitHub limit): a proof that reads GitHub on its own is red", () => {
  assert.throws(() => assertGithubRead(replaced(read(CRATE_PROOF), 'import { githubGet } from "./github-read.mjs";', ""), read(NPM_PROOF), read(READER)), assert.AssertionError);
});

// Point 3 and point 4: the npm publication refuses a ref other than main by itself; a live read is E404 (not live) or a value, and any other error is red.
function assertNpmPublish(text) {
  const inputs = one(parseYaml(text).jobs.publish, "Check the inputs");
  assert.match(String(inputs.run), /test "\$REF" = refs\/heads\/main \|\| \{ echo "::error::publish from main, not \$REF"; exit 1; \}/, "a publication refuses a ref other than main");
  assert.equal(String(inputs.env?.REF), "${{ github.ref }}", "the ref is the run's own ref");
  assert.match(text, /npm_view\(\) \{/, "the registry reads go through one helper");
  assert.match(text, /grep -q E404 "\$RUNNER_TEMP\/npm-view\.err" && return 3/, "E404 is the answer not live");
  assert.match(text, /failed three times/, "any other error is retried, then red");
  assert.ok(!/npm view[^\n]*\|\| true/.test(text), "no registry read hides its error with || true");
}
test("npm publication: a ref other than main is refused, and the registry reads tell not-live from an error", () => assertNpmPublish(read(".github/workflows/publish-npm-owner.yml")));
test("mutation (npm ref): a publication without the main check is red", () => {
  const lock = 'test "$REF" = refs/heads/main || { echo "::error::publish from main, not $REF"; exit 1; }';
  const text = read(".github/workflows/publish-npm-owner.yml").replaceAll(lock, "true");
  assert.throws(() => assertNpmPublish(text), assert.AssertionError);
});
test("mutation (npm live read): a live read that hides every error with || true is red", () => {
  const text = replaced(read(".github/workflows/publish-npm-owner.yml"), 'if live=$(npm_view "$name@$version" dist.integrity); then', 'if live=$(npm view "$name@$version" dist.integrity 2>/dev/null || true); then');
  assert.throws(() => assertNpmPublish(text), assert.AssertionError);
});
test("mutation (npm live read): a helper that treats every error as not live is red", () => {
  const text = replaced(read(".github/workflows/publish-npm-owner.yml"), 'grep -q E404 "$RUNNER_TEMP/npm-view.err" && return 3', "return 3");
  assert.throws(() => assertNpmPublish(text), assert.AssertionError);
});

// Point 5: left-out rows are counted apart, and a crate whose every row is left out is red.
function assertVerdict(src) {
  assert.match(src, /count\("fail"\) === 0 && allLeft\.length === 0/, "a fail is red, and so is a crate whose every row is left out");
  assert.match(src, /\$\{count\("left out"\)\} left out/, "the summary counts left-out rows apart from passes");
}
test("live consumer: the summary counts left-out rows apart, and a crate with only left-out rows is red", () => {
  assertVerdict(read(LIVE));
  const row = (name, result) => ({ kind: "crate", name, version: "1", result, reason: "" });
  assert.deepEqual(verdict([row("a", "pass"), row("a", "left out")]), { ok: true, line: "1 pass, 1 left out, 0 fail", allLeft: [] });
  assert.equal(verdict([row("a", "left out"), row("a", "left out")]).ok, false, "a crate with every row left out is red");
  assert.deepEqual(verdict([row("a", "left out"), row("a", "left out")]).allLeft, ["a"]);
  assert.equal(verdict([row("a", "pass"), row("b", "fail")]).ok, false);
});
test("mutation (left out): a verdict that lets a crate of left-out rows pass is red", () => {
  assert.throws(() => assertVerdict(replaced(read(LIVE), 'return { ok: count("fail") === 0 && allLeft.length === 0, line', 'return { ok: count("fail") === 0, line')), assert.AssertionError);
});

test("pack-npm.sh: a check goes on only past the answer not published yet", () => assertPackPins(read(PACK_SCRIPT)));
test("mutation (pins): a check that hides every pin failure with || echo is red", () => {
  const text = replaced(read(PACK_SCRIPT), "pins=0\n", "pins=0\n  node scripts/ci/publish-pins.mjs \"$name\" || echo hidden\n");
  assert.throws(() => assertPackPins(text), assert.AssertionError);
});
test("mutation (pins): a check that lets every answer through is red", () => {
  assert.throws(() => assertPackPins(replaced(read(PACK_SCRIPT), "grep -v 'which npm does not hold'", "cat")), assert.AssertionError);
});

// Point 10: Chrome for Testing is put where a default build looks, on each of the three systems, and its program is where that system runs it.
import { executable, managedRoot, platformKey } from "./provision-chrome.mjs";
const CHROME_SYSTEMS = [
  { platform: "linux", arch: "x64", home: "/home/u", env: {}, key: "linux64", root: ["/home/u", ".local", "share"], program: ["chrome-linux64", "chrome"] },
  { platform: "darwin", arch: "arm64", home: "/Users/u", env: {}, key: "mac-arm64", root: ["/Users/u", "Library", "Application Support"], program: ["chrome-mac-arm64", "Google Chrome for Testing.app", "Contents", "MacOS", "Google Chrome for Testing"] },
  { platform: "win32", arch: "x64", home: "C:\\Users\\u", env: { LOCALAPPDATA: "C:\\Users\\u\\AppData\\Local" }, key: "win64", root: ["C:\\Users\\u\\AppData\\Local"], program: ["chrome-win64", "chrome.exe"] },
];
test("Chrome goes to the managed root a default build reads, and its program is the path each system runs, on linux, macos and windows", () => {
  for (const system of CHROME_SYSTEMS) {
    const root = managedRoot({ platform: system.platform, home: system.home, env: system.env });
    assert.equal(root, path.join(...system.root, "Orthic Labs", "shared", "chrome-for-testing"), system.platform);
    assert.equal(platformKey(system.platform, system.arch), system.key, system.platform);
    assert.equal(executable(path.join(root, "current"), system.key), path.join(root, "current", ...system.program), system.platform);
  }
});
test("managedRoot: XDG_DATA_HOME is the linux data folder when it is set", () => {
  assert.equal(managedRoot({ platform: "linux", home: "/home/u", env: { XDG_DATA_HOME: "/data" } }), path.join("/data", "Orthic Labs", "shared", "chrome-for-testing"));
});
// The workflow: both crate jobs provision on every system through managedRoot; the sandbox is linux only and is the only step that exports the executable.
function assertChromeSystems(provision, workflowText) {
  assert.match(provision, /if \(platform === "darwin"\) appData = path\.join\(home, "Library", "Application Support"\);/, "macos has its own managed folder");
  assert.match(provision, /else if \(platform === "win32"\) appData = env\.LOCALAPPDATA/, "windows has its own managed folder");
  assert.match(provision, /else appData = env\.XDG_DATA_HOME/, "linux has its own managed folder");
  assert.equal((workflowText.match(/managedRoot\(\)\)'/g) ?? []).length, 1, "the check provisions with managedRoot; the publishing job tests nothing and provisions nothing");
  assert.equal((workflowText.match(/if \[ "\$RUNNER_OS" = Linux \]; then/g) ?? []).length, 1, "the sandbox is linux only, in the check");
  assert.ok(!workflowText.includes('$HOME/.local/share/Orthic Labs'), "no managed folder is hard-coded in the workflow");
}
test("chrome on every system: each system's managed folder, and the sandbox is linux only", () => {
  assertChromeSystems(read("scripts/ci/provision-chrome.mjs"), read(".github/workflows/publish-crate-owner.yml"));
});
test("mutation (chrome): a system taken out of managedRoot is red", () => {
  const src = read("scripts/ci/provision-chrome.mjs");
  assert.throws(() => assertChromeSystems(replaced(src, 'else if (platform === "win32") appData = env.LOCALAPPDATA', 'else if (platform === "win33") appData = env.LOCALAPPDATA'), read(".github/workflows/publish-crate-owner.yml")), assert.AssertionError);
  assert.throws(() => assertChromeSystems(replaced(src, 'if (platform === "darwin") appData = path.join(home, "Library", "Application Support");', ""), read(".github/workflows/publish-crate-owner.yml")), assert.AssertionError);
});
test("mutation (chrome): a check whose sandbox runs on every system is red", () => {
  const wf = read(".github/workflows/publish-crate-owner.yml");
  assert.throws(() => assertChromeSystems(read("scripts/ci/provision-chrome.mjs"), replaced(wf, 'if [ "$RUNNER_OS" = Linux ]; then', "if true; then")), assert.AssertionError);
});

// npm units: the gate's plan (select.mjs) finds commands for every public package of the repository, read from its own package.json.
import { pnpmBuildClosureArgs, selectUnits } from "./select.mjs";
test("the gate's npm plan finds commands for every public package of this repository: its build closure, and its test when it has one", () => {
  const folders = fs.readdirSync(path.join(ROOT, "packages"), { withFileTypes: true }).filter((e) => e.isDirectory()).map((e) => e.name);
  const packages = folders.flatMap((folder) => {
    const file = path.join(ROOT, "packages", folder, "package.json");
    if (!fs.existsSync(file)) return [];
    const manifest = JSON.parse(fs.readFileSync(file, "utf8"));
    return manifest.private === true ? [] : [{ name: manifest.name, dir: `packages/${folder}`, scripts: manifest.scripts ?? {} }];
  });
  assert.ok(packages.length > 0, "the repository has public packages");
  const noTest = packages.filter((p) => !p.scripts.test).map((p) => p.name);
  for (const p of packages) {
    const plan = selectUnits({ registry: "npm", units: [p.name], packages, allowNoTest: noTest.includes(p.name) ? [p.name] : [] });
    const build = pnpmBuildClosureArgs([p.name]);
    assert.ok(build.includes("build") && build.includes(`${p.name}...`), `${p.name}: its build closure is a command`);
    if (p.scripts.test) assert.deepEqual(plan.npm.test, [p.dir], `${p.name}: its test script runs`);
    else assert.deepEqual(plan.noTest, [p.name], `${p.name}: no test script is the gate's allowed-no-test`);
  }
});
test("mutation (npm plan): a package with no build closure is refused, so no plan is empty of commands", () => {
  assert.throws(() => pnpmBuildClosureArgs([]), /no packages to build/);
});

// The Mac runner: one input in each workflow, used only by the check, and the summary names the machine.
function assertMacRunner(text) {
  const wf = parseYaml(text);
  const input = wf.on.workflow_dispatch.inputs.mac_runner;
  assert.ok(input, "a mac_runner input");
  assert.deepEqual(input.options.map(String), ["macos-15", "macos-26"], "the choices");
  assert.equal(String(input.default), "macos-26");
  assert.equal(wf.jobs.check["runs-on"].includes("inputs.mac_runner"), true, "the check's runner comes from the input");
  assert.ok(!/'macos-26'|'macos-15'/.test(String(text).split("\n").filter((l) => /runs-on/.test(l)).join("\n")), "no runner name is written into runs-on");
  assert.ok(stepsOf(wf.jobs.check).some((s) => s.name === "Name the machine in the summary" && String(s.run).includes("machine")), "the summary names the machine");
}
test("the Mac runner is one input per workflow, used only by the check, and the summary names the machine", () => {
  assertMacRunner(read(".github/workflows/publish-npm-owner.yml"));
  assertMacRunner(read(".github/workflows/publish-crate-owner.yml"));
});
test("mutation (mac runner): a check that writes its runner name in is red", () => {
  const text = replaced(read(".github/workflows/publish-npm-owner.yml"), "inputs.system == 'macos' && inputs.mac_runner ||", "inputs.system == 'macos' && 'macos-26' ||");
  assert.throws(() => assertMacRunner(text), assert.AssertionError);
});
