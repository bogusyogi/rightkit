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
  for (const name of [LINUX_LIBS, CHROME, LINT]) assert.equal(one(publish, name).if, "${{ matrix.linux }}", `"${name}" runs on linux only`);
  const none = one(publish, NO_LINUX);
  assert.equal(none.if, "${{ !matrix.linux }}", "a crate with no linux says in its log that nothing is linted or tested here");
  assert.match(String(none.run), /is not written for linux: no lint or test runs on linux here/);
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
  assert.match(crates.run, /takes only names never published, or the version being published/);
}

test("the crate publication: linux steps run on linux only, a crate with no linux is packed without building, and new names accept the version live", () => {
  assertCrateLinux(crate());
});

const CRATE_MUTATIONS = [
  ["the lint runs on every crate", (d) => { one(d.jobs.publish, LINT).if = undefined; }],
  ["the linux libraries run on every crate", (d) => { one(d.jobs.publish, LINUX_LIBS).if = undefined; }],
  ["a crate with no linux is not named in the log", (d) => { d.jobs.publish.steps = stepsOf(d.jobs.publish).filter((s) => s.name !== NO_LINUX); }],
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
  assert.equal(count.run, COUNT_NPM, "the check counts the tests that ran");
  assert.equal(String(count["continue-on-error"]), "true", "the report reads the count's outcome");
  assert.ok(indexOf(check, (s) => s === count) > indexOf(check, (s) => s === test1), "the count follows the test");
  const report = one(check, REPORT);
  assert.equal(report.env.CONSUMER, "${{ steps.consumer.outcome }}", "a failed install is named by the report");
  assert.equal(report.env.TESTS_RAN, "${{ steps.tests-ran.outcome }}", "a failed count is named by the report");
  assert.match(report.run, /"consumer:\$CONSUMER"/);
  assert.match(report.run, /"tests-ran:\$TESTS_RAN"/);
}

test("the npm workflow installs the packed archive before npm publish, and a check counts its tests", () => assertNpmCounts(npm()));

function assertCrateCounts(doc) {
  const lint = one(doc.jobs.check, LINT).run;
  assert.match(String(lint), /: > "\$RUNNER_TEMP\/test-output"/, "the test output starts empty");
  assert.match(String(lint), /cat "\$RUNNER_TEMP\/step\.log" >> "\$RUNNER_TEMP\/test-output"/, "the output of each test row is kept");
  assert.match(String(lint), /if \[ -z "\$ONLY" \]; then\n\s*node scripts\/ci\/test-count\.mjs crate "\$CRATE" "\$SYSTEM" "\$RUNNER_TEMP\/test-output" \|\| echo "red: no test ran on \$SYSTEM" >> "\$reds"\n\s*fi/,
    "a full run counts its tests, and is red when none ran");
}

test("the crate check counts the tests that ran over its rows, and a full run with none is red", () => assertCrateCounts(crate()));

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
  ["the count is not run", (d) => { const l = one(d.jobs.check, LINT); l.run = replaced(l.run, "node scripts/ci/test-count.mjs crate", "echo skipped"); }],
  ["the output of the rows is not kept", (d) => { const l = one(d.jobs.check, LINT); l.run = replaced(l.run, 'cat "$RUNNER_TEMP/step.log" >> "$RUNNER_TEMP/test-output"', ":"); }],
  ["a run with no test is not red", (d) => { const l = one(d.jobs.check, LINT); l.run = replaced(l.run, '|| echo "red: no test ran on $SYSTEM" >> "$reds"', "|| true"); }],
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
    const doc = crate();
    mutate(doc);
    assert.throws(() => assertCrateCounts(doc), assert.AssertionError);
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
  assert.equal(check["runs-on"], "${{ inputs.system == 'linux' && 'ubuntu-24.04' || inputs.system == 'macos' && 'macos-26' || 'windows-2025' }}", "each system runs on its own runner");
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
  assert.match(src, /import \{ knownRed \} from "\.\/publish-batch\.mjs";/, "the proof reads ci/known-red.json through the reader both publishing routes share");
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
