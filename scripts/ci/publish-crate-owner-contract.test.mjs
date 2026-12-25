// publish-crate-owner publishes the crates and commit the owner names, each after its own qualification on the system it is written for.
// A check runs that same qualification on linux, macos or windows, from any branch, and publishes nothing. Every rule has a test that its
// refusal holds and one that the case it allows passes. The workflow is read with the repository's strict parser. The shell blocks of the
// plan and of the publishing job run here against stand-ins: a local git origin, a fake `cargo metadata` that prints a fixture, and a
// local registry and GitHub API that answer as the real ones do, refusals included.
import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import { checkJobName } from "./publish-proof.mjs";
import { parseYaml } from "./workflow-yaml.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const WORKFLOW = path.join(ROOT, ".github", "workflows", "publish-crate-owner.yml");
const FOLDER = fileURLToPath(new URL("../../.github/workflows/", import.meta.url));
const load = () => parseYaml(fs.readFileSync(WORKFLOW, "utf8"));
const REPOSITORY = "bogusyogi/rightkit";
const CHECKOUT = "actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1";
const INPUTS = "Check the inputs";
const COMMIT_ON_MAIN = "The commit is on main";
const TOOLS = "The tools are the branch's for a check";
const CRATES = "Every crate is publishable and checked on this system";
const BATCH = "One run for a publication";
const PROVEN = "The proof of every crate of a publication";
const PROOF = "The passed checks of this crate, proved by the plan";
const RUST = "Install the Rust toolchain rust-toolchain.toml pins";
const LINUX_LIBS = "Install the Linux system libraries RightKit crates build against";
const CHROME = "Put the pinned Chrome for Testing in place for a crate whose tests drive it";
const VULKAN = "Provision the pinned Vulkan SDK (rightkit-tts, rightkit-tts-qwen-sys, rightkit-tts-qwen)";
const APPCONTAINER = "Give app containers the Windows 11 device permissions";
const SEARCH = "Switch Windows Search on for rightkit-fsindex";
const LINT = "Lint and test the crate";
const CHECK_PACK = "Package the crate with the siblings crates.io lacks and check the archive";
const PUBLISH_PACK = "Package the crate once and check the archive against registry dependencies";
const UPLOAD = "Upload the exact checked archive and read the index checksum back";
const UPLOAD_RUN = 'node scripts/ci/owner-upload.mjs "$RUNNER_TEMP/owner-publish" "$CRATE"';
const RUNNER = "${{ inputs.system == 'linux' && 'ubuntu-24.04' || inputs.system == 'macos' && 'macos-26' || 'windows-2025' }}";

const stepsOf = (job) => job.steps ?? [];
const runOf = (job) => stepsOf(job).map((s) => String(s.run ?? "")).join("\n");
export function stepNamed(job, name) {
  const found = stepsOf(job).filter((s) => s.name === name);
  assert.equal(found.length, 1, `exactly one step named "${name}"`);
  return found[0];
}
const indexOfStep = (job, name) => stepsOf(job).findIndex((s) => s.name === name);

/** The contract of the workflow's shape. Throws an AssertionError naming the first statement that does not hold. */
export function assertCrateOwnerDoc(doc) {
  const { plan, publish, check } = doc.jobs;
  assert.deepEqual(Object.keys(doc.jobs), ["plan", "publish", "check"]);
  assert.deepEqual(doc.permissions, { contents: "read" }, "the workflow reads only");
  assert.deepEqual(doc.concurrency, { group: "${{ inputs.check_only && format('publish-check-{0}', github.run_id) || inputs.new_names && 'publish-crates-new' || 'publish-crates' }}", "cancel-in-progress": "false" }, "a run queues as a whole: a check by its run, new names on their own, the others one queue");
  const inputs = doc.on.workflow_dispatch.inputs;
  assert.equal(inputs.system.type, "choice");
  assert.deepEqual(inputs.system.options, ["linux", "macos", "windows"]);
  assert.equal(String(inputs.system.default), "linux", "a publication is linux; a check names its system");
  assert.equal(inputs.proof_runs.type, "string");
  assert.notEqual(inputs.proof_runs.required, true, "the plan asks proof_runs of a publication, not of a check");
  assert.equal(inputs.new_names.type, "boolean");
  assert.equal(String(inputs.new_names.default), "false");
  assert.equal(String(inputs.check_only.default), "false", "a run publishes unless asked only to check");
  assert.equal(String(inputs.parallel.default ?? ""), "", "the width is 20 for a check and 1 for a publication unless named");
  assert.equal(String(plan["timeout-minutes"]), "15");
  assert.equal(plan.if, undefined);
  assert.equal(publish.if, "${{ !inputs.check_only }}");
  assert.equal(check.if, "${{ inputs.check_only }}");
  assert.equal(publish.needs, "plan");
  assert.equal(check.needs, "plan");
  assert.equal(publish.environment, "release");
  assert.equal(check.environment, undefined, "a check has no environment and so no key");
  assert.deepEqual(publish.permissions, { actions: "read", contents: "read" }, "the publishing job reads the checks of its proof and nothing else");
  assert.ok(check.permissions === undefined || JSON.stringify(check.permissions) === '{"contents":"read"}', "a check reads only");
  assert.equal(publish["runs-on"], "ubuntu-24.04");
  assert.equal(check["runs-on"], RUNNER, "a check runs where its system's CI runs");
  assert.equal(check.name, "${{ matrix.name }}", "the job is named as publish-proof.mjs reads it");
  assert.equal(String(publish["timeout-minutes"]), "60");
  assert.equal(String(check["timeout-minutes"]), "60");
  assert.deepEqual(plan.outputs, { matrix: "${{ steps.proof.outputs.matrix }}", width: "${{ steps.crates.outputs.width }}" });
  assert.deepEqual(check.strategy, { "fail-fast": "false", "max-parallel": "${{ fromJSON(needs.plan.outputs.width) }}", matrix: "${{ fromJSON(needs.plan.outputs.matrix) }}" }, "a check's crates all run, one refusal does not stop the rest");
  assert.deepEqual(publish.strategy, { "fail-fast": "${{ needs.plan.outputs.width == '1' }}", "max-parallel": "${{ fromJSON(needs.plan.outputs.width) }}", matrix: "${{ fromJSON(needs.plan.outputs.matrix) }}" }, "one crate at a time stops at a refusal; a wider publication does not");
  assert.equal(check.concurrency, undefined, "no job has a queue: GitHub keeps one running and one waiting job per group, so the entries of a matrix would cancel each other");
  assert.equal(publish.concurrency, undefined, "no job has a queue: the run's queue is the one above");
  assert.deepEqual(check.env, { CRATE: "${{ matrix.crate }}", SYSTEM: "${{ inputs.system }}", ONLY: "${{ inputs.only }}" });
  assert.deepEqual(publish.env, { CRATE: "${{ matrix.crate }}" });
  for (const job of [plan, publish, check]) {
    assert.equal(job["continue-on-error"], undefined);
    assert.deepEqual(job.defaults, { run: { shell: "bash" } }, "bash everywhere");
    const checkouts = stepsOf(job).filter((s) => String(s.uses ?? "").startsWith("actions/checkout@"));
    assert.equal(checkouts.length, 1);
    assert.equal(checkouts[0].uses, CHECKOUT);
    assert.equal(checkouts[0].with.ref, "${{ inputs.commit }}");
    assert.equal(String(checkouts[0].with["persist-credentials"]), "false");
    assert.equal(String(checkouts[0].with["fetch-depth"]), "0", "history: the tools of a branch and the commits of a proof are read from it");
    for (const step of stepsOf(job)) {
      assert.equal(step["continue-on-error"], undefined);
      assert.doesNotMatch(String(step.run ?? ""), /\$\{\{/, "inputs reach a script through env only");
      if (job === publish) { if (step.if !== undefined) assert.match(String(step.if), /^\$\{\{ !?matrix\.linux \}\}$/, "the publishing job skips a step only on a crate without linux"); }
      else if (job !== check) assert.equal(step.if, undefined, "the plan skips no step");
      else if (step.if !== undefined) assert.match(String(step.if), /inputs\.system|matrix\.crate|^\$\{\{ always\(\) && steps\.lint\.outputs\.reached == 'true' && inputs\.only == '' \}\}$/, "a check skips a step only by its system or crate; packaging also follows a red lint or test, never a set-up that failed");
    }
  }
  // Only the upload holds the registry token; the proof holds the run's own token and nothing that publishes.
  assert.doesNotMatch(JSON.stringify([doc.env ?? null, plan, check]), /secrets\./, "no token outside the upload");
  assert.doesNotMatch(JSON.stringify(check), /owner-upload/, "a check uploads nothing");
  const holders = stepsOf(publish).filter((s) => /secrets\./.test(JSON.stringify(s)));
  assert.equal(holders.length, 1);
  assert.equal(holders[0], stepsOf(publish).at(-1));
  assert.equal(holders[0].run, UPLOAD_RUN, "only the uploader runs beside the token");
  assert.equal(holders[0].env?.CARGO_REGISTRY_TOKEN, "${{ secrets.CARGO_REGISTRY_TOKEN }}");
  // a) the plan's inputs and b) the branch rule
  const inputsStep = stepNamed(plan, INPUTS);
  assert.match(inputsStep.run, /\^\[0-9a-f\]\{40\}\$/, "a full commit SHA");
  assert.match(inputsStep.run, /\^rightkit-\[a-z0-9-\]\+/, "crate names are rightkit-<name>");
  assert.match(inputsStep.run, /\[\[ "\$PARALLEL" =~/, "the width is checked");
  assert.deepEqual(Object.keys(inputsStep.env).sort(), ["CHECK_ONLY", "COMMIT", "CRATES", "ONLY", "PARALLEL", "PROOF_RUNS", "REF", "SYSTEM"]);
  assert.match(inputsStep.run, /refs\/heads\//, "a check may name any branch");
  assert.match(inputsStep.run, /test "\$REF" = refs\/heads\/main/, "a publication is tested to come from main");
  assert.match(inputsStep.run, /publish from main/, "a publication is from main");
  assert.match(inputsStep.run, /proof_runs/, "a publication names its proof");
  const commit = stepNamed(plan, COMMIT_ON_MAIN);
  assert.match(commit.run, /CHECK_ONLY/, "a check skips the main test");
  assert.match(commit.run, /merge-base --is-ancestor "\$COMMIT" origin\/main/);
  assert.equal(indexOfStep(plan, COMMIT_ON_MAIN) > indexOfStep(plan, INPUTS), true);
  // d) the tools of the branch
  for (const job of [plan, check]) assert.match(stepNamed(job, TOOLS).run, /git checkout "\$GITHUB_SHA" -- scripts\/ci/);
  // c) and e) the crates, their systems, their live versions and the one batch
  const crates = stepsOf(plan).find((s) => s.id === "crates");
  assert.ok(crates, "a step with id crates");
  assert.equal(crates.name, CRATES);
  assert.match(crates.run, /check-systems\.mjs/);
  assert.match(crates.run, /is written for no system/, "a publication refuses only a crate written for no system: a crate with no linux is published from its own systems' proof");
  assert.match(crates.run, /left out: \$crate is not written for/, "a check names the crate it leaves out and checks the rest");
  assert.match(crates.run, /no crate is left to check on/, "a check is red only when nothing is left");
  assert.match(crates.run, /is not publishable/);
  assert.match(crates.run, /select\(\.kind != "dev"\)/, "dependencies name the crates a run needs");
  assert.match(crates.run, /test -z "\$needs" \|\| \{ .*publish with parallel=1"; exit 1; \}/, "a publication of dependent crates is one at a time");
  assert.match(crates.run, /NEW_NAMES|new_names|publish-crates-new/, "new names get a queue of their own");
  assert.match(crates.run, /uploader compares it/, "a live version goes on to the uploader");
  const batch = stepNamed(plan, BATCH);
  assert.match(batch.run, /publish-batch\.mjs --one-run "\$COMMIT"/);
  assert.ok(!/length == 1/.test(batch.run), "a publication is not refused for its number of batches");
  assert.match(batch.run, /CHECK_ONLY/, "the known-red list binds a publication only");
  // The check job: its own system's set-up, the system passed to the two scripts, the sandbox admitting a check
  assert.equal(stepsOf(check)[0].uses, CHECKOUT, "the checkout comes first");
  assert.equal(stepsOf(check)[1].name, TOOLS, "the tools of the branch are in place before anything runs");
  assert.equal(stepNamed(check, LINUX_LIBS).if, "${{ inputs.system == 'linux' }}");
  const chrome = stepNamed(check, CHROME);
  assert.equal(chrome.if, "${{ inputs.system == 'linux' }}");
  assert.equal(chrome.env?.RIGHTKIT_CHECK_ONLY, "${{ inputs.check_only }}", "the sandbox admits a check from a branch");
  assert.equal(stepNamed(check, VULKAN).if, "${{ inputs.system == 'windows' && startsWith(matrix.crate, 'rightkit-tts') }}");
  assert.match(stepNamed(check, VULKAN).run, /vulkansdk-windows-X64-/);
  assert.equal(stepNamed(check, APPCONTAINER).if, "${{ inputs.system == 'windows' }}");
  assert.match(stepNamed(check, APPCONTAINER).run, /appcontainer-devices\.ps1/);
  assert.equal(stepNamed(check, SEARCH).if, "${{ inputs.system == 'windows' && matrix.crate == 'rightkit-fsindex' }}");
  assert.match(stepNamed(check, SEARCH).run, /windows-search\.ps1/);
  const lint = stepNamed(check, LINT);
  assert.match(lint.run, /linux-feature-rows\.mjs "\$CRATE" "\$SYSTEM"/);
  assert.match(lint.run, /-- -D warnings/);
  assert.match(lint.run, /cargo test --locked/);
  assert.match(lint.run, /ulimit -c 0/);
  assert.match(stepNamed(check, CHECK_PACK).run, /check-pack\.mjs "\$CRATE" "\$SYSTEM"/);
  // A check's lint runs every row and keeps each red to the end; the archive follows a lint that reached its end, never a set-up that failed
  assert.equal(lint.id, "lint", "the lint step is named so the archive can read whether it reached its end");
  assert.match(lint.run, /reds=/, "a red is kept, not exited at");
  assert.match(lint.run, /-ne 101/, "cargo's status 101 is a red result; any other status is no result");
  assert.match(lint.run, /echo "reached=true" >> "\$GITHUB_OUTPUT"/, "the step says it reached its end");
  assert.match(lint.run, /cat "\$reds"; exit 1/, "the step ends red with its list");
  assert.equal(stepNamed(check, CHECK_PACK).if, "${{ always() && steps.lint.outputs.reached == 'true' && inputs.only == '' }}", "the archive runs after a red lint, not after a set-up that failed, and not for only");
  assert.equal(doc["run-name"], "publish-crate-owner ${{ inputs.check_only && 'check' || 'publish' }} @ ${{ inputs.commit }}${{ inputs.only != '' && ' only' || '' }}: ${{ inputs.crates }}", "the title names its kind and commit first, and an only check says only after the commit");
  const onlyInput = doc.on.workflow_dispatch.inputs.only;
  assert.ok(onlyInput, "only is an input");
  assert.equal(onlyInput.type, "string", "only is text of test names");
  assert.equal(String(onlyInput.default ?? ""), "", "only is empty by default");
  assert.equal(check.env?.ONLY, "${{ inputs.only }}", "the check's tests read only");
  assert.equal(stepNamed(plan, INPUTS).env?.ONLY, "${{ inputs.only }}", "the inputs are checked for only");
  assert.ok(stepNamed(plan, INPUTS).run.includes("^[A-Za-z0-9_:]+(\\ [A-Za-z0-9_:]+)*$"), "only is checked against its names' form");
  assert.match(stepNamed(plan, INPUTS).run, /only is for a check/, "only is refused for a publication");
  // The publishing job: the proof first, then the same qualification, the archive, and the upload last
  assert.match(String(stepsOf(publish)[1].uses ?? ""), /^actions\/setup-node@/, "node is set up before the proof, so its version is the one named");
  assert.equal(stepsOf(publish)[2].name, PROOF, "without a proof no later step runs");
  const proof = stepNamed(publish, PROOF);
  assert.equal(proof.env?.RUNS, "${{ matrix.runs }}", "the publishing job keeps the run ids the plan named");
  assert.ok(!/publish-proof\.mjs/.test(proof.run), "the publishing job does not read the proof again");
  assert.equal(stepNamed(publish, UPLOAD).name, stepsOf(publish).at(-1).name);
  const run = runOf(publish);
  const order = ["cargo clippy --locked", "cargo test --locked", "cargo package --locked", "cargo check --locked", "owner-upload.mjs"].map((s) => run.indexOf(s));
  assert.ok(order.every((at, i) => at >= 0 && (i === 0 || at > order[i - 1])), "lint, test, package, check the archive, upload");
  assert.match(run, /-- -D warnings/);
  assert.ok(run.indexOf("chrome-linux-sandbox.mjs") > run.indexOf("node scripts/ci/provision-chrome.mjs") && run.indexOf("chrome-linux-sandbox.mjs") < run.indexOf("cargo test --locked"), "the pinned Chrome and its sandbox are in place before the tests");
  assert.ok(run.includes("kernel.core_pattern=core") && run.indexOf("ulimit -c 0") > 0 && run.indexOf("ulimit -c 0") < run.indexOf("cargo test --locked"), "a crashed process is not held for a core dump");
  assert.ok(run.includes('[ "$CRATE" != rightkit-tauri-shell ] || display=(xvfb-run -a)') && run.includes('${display[@]+"${display[@]}"} cargo test --locked'), "tests that open real windows get a display");
  assert.ok(run.includes('RIGHTKIT_CHROME_FOR_TESTING_ROOT="$HOME/.local/share/Orthic Labs/shared/chrome-for-testing"'), "Chrome goes where a default build looks");
  assert.ok(fs.readFileSync(path.join(ROOT, "crates", "rightkit-browser", "src", "config.rs"), "utf8").includes('app_data.join("Orthic Labs/shared/chrome-for-testing")'), "that is still the crate's managed folder");
  assert.doesNotMatch(JSON.stringify(doc), /no-sandbox/);
  assert.match(run, /rust-toolchain\.toml/);
  assert.match(run, /\.target_directory/);
  assert.ok(run.includes('cargo package --locked --manifest-path "$manifest" --target-dir "$target"'));
  assert.ok(run.includes('archive="$target/package/$CRATE-$version.crate"'));
  assert.ok(run.includes('extracted="$target/package/$CRATE-$version"'));
  assert.ok(stepNamed(publish, PUBLISH_PACK));
  assert.equal(stepNamed(publish, RUST).run.includes("rustc --version"), true);
  assert.ok(stepNamed(check, RUST).run.includes("rustc --version"), "a check installs the same toolchain");
  return true;
}

test("the committed publish-crate-owner workflow holds its contract", () => {
  assert.equal(assertCrateOwnerDoc(load()), true);
});

// Every mutation undoes one rule of the request or one way of the old workflow. Each must fail with an assertion, never with a crash.
const mutations = [
  ["a crashed renderer waits for a core dump", (d) => { for (const job of [d.jobs.publish, d.jobs.check]) { const s = stepNamed(job, LINT); s.run = s.run.replace("ulimit -c 0", ""); } }],
  ["the window tests lose their display", (d) => { for (const job of [d.jobs.publish, d.jobs.check]) { const s = stepNamed(job, LINT); s.run = s.run.replace('${display[@]+"${display[@]}"} ', ""); } }],
  ["the tests run without the pinned Chrome", (d) => { for (const job of [d.jobs.publish, d.jobs.check]) job.steps = stepsOf(job).filter((s) => !/provision-chrome/.test(String(s.run ?? ""))); }],
  ["dependent crates publish side by side", (d) => { const s = stepNamed(d.jobs.plan, CRATES); s.run = s.run.replace('test -z "$needs"', "echo"); }],
  ["parallel is not checked", (d) => { const s = stepNamed(d.jobs.plan, INPUTS); s.run = s.run.replace('[[ "$PARALLEL"', 'true "$PARALLEL"'); }],
  ["the tests go", (d) => { const s = stepNamed(d.jobs.publish, LINT); s.run = s.run.replace("cargo test", "cargo build"); }],
  ["lint findings pass", (d) => { const s = stepNamed(d.jobs.publish, LINT); s.run = s.run.replace("-- -D warnings", ""); }],
  ["a failed test is ignored", (d) => { stepNamed(d.jobs.publish, LINT)["continue-on-error"] = true; }],
  ["the archive is read from the member directory instead of Cargo's target", (d) => { const s = stepNamed(d.jobs.publish, PUBLISH_PACK); s.run = s.run.replace('archive="$target/package/', 'archive="$PWD/crates/$CRATE/target/package/'); }],
  ["the archive is not checked", (d) => { const s = stepNamed(d.jobs.publish, PUBLISH_PACK); s.run = s.run.replace("cargo check --locked", "echo"); }],
  ["a check takes the registry token", (d) => { d.jobs.check.env.CARGO_REGISTRY_TOKEN = "${{ secrets.CARGO_REGISTRY_TOKEN }}"; }],
  ["a check uploads", (d) => { stepNamed(d.jobs.check, CHECK_PACK).run += "\nnode scripts/ci/owner-upload.mjs x y"; }],
  ["a check holds the publish queue", (d) => { d.concurrency.group = "publish-crates"; }],
  ["a job queues its own matrix entries", (d) => { d.jobs.publish.concurrency = { group: "${{ matrix.crate }}", "cancel-in-progress": false }; }],
  ["the proof runs before node is set up", (d) => { const [setup] = d.jobs.publish.steps.filter((s) => String(s.uses ?? "").startsWith("actions/setup-node@")); d.jobs.publish.steps = d.jobs.publish.steps.filter((s) => s !== setup); d.jobs.publish.steps.splice(2, 0, setup); }],
  ["a check also publishes", (d) => { delete d.jobs.publish.if; }],
  ["a check runs on the wrong runner", (d) => { d.jobs.check["runs-on"] = "ubuntu-24.04"; }],
  ["a check has an environment", (d) => { d.jobs.check.environment = "release"; }],
  ["a check skips its tests", (d) => { d.jobs.check.steps = stepsOf(d.jobs.check).filter((s) => s.name !== LINT); }],
  ["a check takes no tools from its branch", (d) => { d.jobs.check.steps = stepsOf(d.jobs.check).filter((s) => s.name !== TOOLS); }],
  ["the check's tools step runs after the tests", (d) => { const i = indexOfStep(d.jobs.check, TOOLS); const [s] = d.jobs.check.steps.splice(i, 1); d.jobs.check.steps.push(s); }],
  ["the windows set-up is left out", (d) => { d.jobs.check.steps = stepsOf(d.jobs.check).filter((s) => s.name !== APPCONTAINER); }],
  ["the vulkan set-up runs everywhere", (d) => { stepNamed(d.jobs.check, VULKAN).if = "${{ inputs.system == 'windows' || true }}"; }],
  ["the linux libraries run on every system", (d) => { stepNamed(d.jobs.check, LINUX_LIBS).if = undefined; }],
  ["a check runs the linux-only sandbox without its check flag", (d) => { delete stepNamed(d.jobs.check, CHROME).env; }],
  ["the check's lint is not told its system", (d) => { stepNamed(d.jobs.check, LINT).run = stepNamed(d.jobs.check, LINT).run.replace('"$CRATE" "$SYSTEM"', '"$CRATE"'); }],
  ["the check's archive is linux-only", (d) => { stepNamed(d.jobs.check, CHECK_PACK).run = 'node scripts/ci/check-pack.mjs "$CRATE"'; }],
  ["the archive runs after a set-up that failed", (d) => { stepNamed(d.jobs.check, CHECK_PACK).if = "${{ always() }}"; }],
  ["the archive runs with only", (d) => { stepNamed(d.jobs.check, CHECK_PACK).if = "${{ always() && steps.lint.outputs.reached == 'true' }}"; }],
  ["a red row stops the lint at once", (d) => { const step = stepNamed(d.jobs.check, LINT); step.run = step.run.replace('cat "$reds"; exit 1', "exit 1"); }],
  ["only takes any text", (d) => { d.on.workflow_dispatch.inputs.only.type = "choice"; }],
  ["the title does not end in only", (d) => { d["run-name"] = "publish-crate-owner ${{ inputs.crates }} @ ${{ inputs.commit }}${{ inputs.check_only && ' (check only)' || '' }}"; }],
  ["the plan does not check only's names", (d) => { const step = stepNamed(d.jobs.plan, INPUTS); step.run = step.run.replace(/\[\[ "\$ONLY" =~[^\n]*\n/, ""); }],
  ["the check's system is not an input", (d) => { d.jobs.check.env.SYSTEM = "linux"; }],
  ["the check's name drops its system", (d) => { d.jobs.check.name = "check (${{ matrix.crate }})"; }],
  ["the token reaches the whole publishing job", (d) => { d.jobs.publish.env.CARGO_REGISTRY_TOKEN = "${{ secrets.CARGO_REGISTRY_TOKEN }}"; }],
  ["the token reaches the tests", (d) => { stepNamed(d.jobs.publish, LINT).env = { T: "${{ secrets.CARGO_REGISTRY_TOKEN }}" }; }],
  ["crates publish side by side", (d) => { d.jobs.publish.strategy["max-parallel"] = "4"; }],
  ["a refused crate no longer stops the ones after it", (d) => { d.jobs.publish.strategy["fail-fast"] = "false"; }],
  ["a check stops at the first refusal", (d) => { d.jobs.check.strategy["fail-fast"] = true; }],
  ["the publishing job has no proof", (d) => { d.jobs.publish.steps = stepsOf(d.jobs.publish).filter((s) => s.name !== PROOF); }],
  ["the proof runs after the tests", (d) => { const i = indexOfStep(d.jobs.publish, PROOF); const [s] = d.jobs.publish.steps.splice(i, 1); d.jobs.publish.steps.splice(d.jobs.publish.steps.indexOf(stepNamed(d.jobs.publish, LINT)) + 1, 0, s); }],
  ["a refused proof is ignored", (d) => { stepNamed(d.jobs.publish, PROOF)["continue-on-error"] = true; }],
  ["the proof reads a secret", (d) => { stepNamed(d.jobs.publish, PROOF).env.GITHUB_TOKEN = "${{ secrets.CARGO_REGISTRY_TOKEN }}"; }],
  ["the publishing job loses the read of checks", (d) => { d.jobs.publish.permissions = { contents: "read" }; }],
  ["the plan takes five minutes", (d) => { d.jobs.plan["timeout-minutes"] = 5; }],
  ["any commit publishes", (d) => { d.jobs.plan.steps = stepsOf(d.jobs.plan).filter((s) => s.name !== COMMIT_ON_MAIN); }],
  ["a check also needs main", (d) => { stepNamed(d.jobs.plan, COMMIT_ON_MAIN).run = 'git fetch --no-tags origin main\ngit merge-base --is-ancestor "$COMMIT" origin/main'; }],
  ["a publication may come from a branch", (d) => { stepNamed(d.jobs.plan, INPUTS).run = stepNamed(d.jobs.plan, INPUTS).run.replace('test "$REF" = refs/heads/main', "true"); }],
  ["an input lands in a script", (d) => { stepNamed(d.jobs.plan, INPUTS).run += "\necho ${{ inputs.crates }}"; }],
  ["the release environment goes", (d) => { delete d.jobs.publish.environment; }],
  ["the queue is one for every crate", (d) => { d.concurrency.group = "publish"; }],
  ["the check's width is one", (d) => { d.jobs.check.strategy["max-parallel"] = 1; }],
  ["the width input has a fixed default", (d) => { d.on.workflow_dispatch.inputs.parallel.default = "4"; }],
  ["a publication may run on another system", (d) => { d.on.workflow_dispatch.inputs.system.default = "macos"; }],
  ["the system is free text", (d) => { delete d.on.workflow_dispatch.inputs.system.options; }],
  ["a check job skips its own setup silently", (d) => { stepNamed(d.jobs.check, RUST).if = "${{ false }}"; }],
  ["the plan skips a step", (d) => { stepNamed(d.jobs.plan, COMMIT_ON_MAIN).if = "${{ inputs.check_only }}"; }],
];
for (const [name, mutate] of mutations) {
  test(`mutation: ${name} fails the contract`, () => {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertCrateOwnerDoc(doc), (error) => error instanceof assert.AssertionError);
  });
}

// A step that always runs and whose script ends in a bare `exit 1`, with no way to leave earlier with success, fails every run of its job.
export function onlyFails(doc) {
  return Object.entries(doc.jobs ?? {}).flatMap(([job, { steps = [] }]) => steps.filter((s) => {
    const lines = String(s.run ?? "").split("\n").filter((l) => l.trim() !== "" && !l.trim().startsWith("#"));
    return s.if === undefined && s["continue-on-error"] === undefined && /^(?:echo .*; *)?exit [1-9]\d*$/.test(lines.at(-1) ?? "") && !lines.some((l) => /\bexit 0\b/.test(l));
  }).map((s) => `${job}: ${s.name ?? s.run}`));
}
// publish-app.yml says at its top why it only refuses: the app route waits for its replacement (orthic#36 RK-03).
const WAITING = ["publish-app.yml retired: Refuse, this route has no producer"];
test("no workflow in the folder can only fail, except the app route that waits for its replacement", () => {
  const files = fs.readdirSync(FOLDER).filter((f) => /\.ya?ml$/.test(f));
  assert.ok(files.length > 5);
  assert.deepEqual(files.flatMap((f) => onlyFails(parseYaml(fs.readFileSync(FOLDER + f, "utf8"))).map((s) => `${f} ${s}`)), WAITING);
  const refusal = { name: "Qualify", run: 'set -uo pipefail\necho "::error::the door has no release stage"\nexit 1\n' };
  assert.deepEqual(onlyFails({ jobs: { qualify: { steps: [refusal] } } }), ["qualify: Qualify"], "the step qualify-direct.yml had");
  assert.deepEqual(onlyFails({ jobs: { a: { steps: [{ ...refusal, if: "${{ failure() }}" }, { run: "for i in 1 2; do try && exit 0; done\nexit 1" }] } } }), [], "a conditional report and a retry loop may fail");
});

// ---- behaviour: the shell blocks run against stand-ins -------------------------------------------------------------------------

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const tmp = (prefix) => { const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix)); made.push(dir); return dir; };
const SHA = (n) => String(n).repeat(40).slice(0, 40);
const INPUT_DEFAULTS = { crates: "rightkit-fx-linux", commit: SHA("a"), system: "linux", parallel: "", check_only: "false", proof_runs: "", new_names: "false", only: "" };
const GITHUB_DEFAULTS = { ref: "refs/heads/main", sha: SHA("b"), run_id: "1", token: "stand-in-token", repository: REPOSITORY };

const git = (dir, ...args) => {
  const result = spawnSync("git", ["-C", dir, "-c", "user.name=stand-in", "-c", "user.email=stand-in@example.invalid", ...args], { encoding: "utf8" });
  assert.equal(result.status, 0, `git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout.trim();
};

/** A repository with the scripts of this checkout, a fixture of crates, and a fake `cargo` that prints the fixture's metadata. */
let BASE = null;
/** The scripts and the release package of this checkout, copied once for every fixture to link. Fixtures and test support are left out. */
function base() {
  if (BASE) return BASE;
  BASE = tmp("rk-owner-base-");
  fs.cpSync(path.join(ROOT, "scripts"), path.join(BASE, "scripts"), { recursive: true });
  fs.cpSync(path.join(ROOT, "packages", "release"), path.join(BASE, "packages", "release"), {
    recursive: true,
    filter: (source) => !/[\\/](fixtures|test-support)(?:[\\/]|$)/.test(source),
  });
  return BASE;
}
/** A copy of a tree made of hard links: the same files, with no copy of their bytes and no symbolic link. */
function linkTree(source, target) {
  fs.mkdirSync(target, { recursive: true });
  for (const entry of fs.readdirSync(source, { withFileTypes: true })) {
    const from = path.join(source, entry.name);
    const to = path.join(target, entry.name);
    if (entry.isDirectory()) linkTree(from, to);
    else fs.linkSync(from, to);
  }
}

function fixture({ crates = [], knownRed = null } = {}) {
  const dir = tmp("rk-owner-");
  linkTree(path.join(base(), "scripts"), path.join(dir, "scripts"));
  linkTree(path.join(base(), "packages"), path.join(dir, "packages"));
  fs.mkdirSync(path.join(dir, "ci"), { recursive: true });
  fs.writeFileSync(path.join(dir, "ci", "gate.config.json"), JSON.stringify({ rust: Object.fromEntries(crates.filter((c) => c.platforms).map((c) => [c.name, { platforms: c.platforms }])) }));
  if (knownRed) fs.writeFileSync(path.join(dir, "ci", "known-red.json"), JSON.stringify(knownRed));
  fs.mkdirSync(path.join(dir, "meta"));
  for (const crate of crates) {
    const crateDir = path.join(dir, "crates", crate.name);
    fs.mkdirSync(path.join(crateDir, "src"), { recursive: true });
    const deps = crate.deps ?? [];
    fs.writeFileSync(path.join(crateDir, "Cargo.toml"), [
      "[package]", `name = "${crate.name}"`, 'version = "0.1.0"', 'edition = "2021"',
      ...(crate.publish?.length === 0 ? ["publish = false"] : []),
      "[dependencies]", ...deps.map((d) => `${d} = { path = "../${d}", version = "0.1.0" }`), "",
    ].join("\n"));
    fs.writeFileSync(path.join(crateDir, "src", "lib.rs"), crate.own ? "#[cfg(windows)]\npub fn platform() {}\n" : "pub fn plain() {}\n");
    fs.writeFileSync(path.join(dir, "meta", `${crate.name}.json`), JSON.stringify({
      packages: [{ name: crate.name, version: "0.1.0", publish: crate.publish ?? null, dependencies: deps.map((name) => ({ name, kind: null })) }],
      target_directory: path.join(dir, "target"),
    }));
  }
  const bin = path.join(dir, "bin");
  fs.mkdirSync(bin);
  fs.writeFileSync(path.join(bin, "cargo"), '#!/usr/bin/env bash\n# A stand-in for `cargo metadata` only: it prints the fixture of the crate named by --manifest-path.\nset -euo pipefail\nmanifest=""\nwhile [ $# -gt 0 ]; do if [ "$1" = --manifest-path ]; then manifest="$2"; fi; shift; done\ncat "$(dirname "$0")/../meta/$(basename "$(dirname "$manifest")").json"\n', { mode: 0o755 });
  git(dir, "init", "-q", "-b", "main");
  git(dir, "add", "-A");
  git(dir, "commit", "-q", "-m", "fixture");
  return { dir, bin, sha: git(dir, "rev-parse", "HEAD") };
}

/** A local HTTP server, on a port the system picks, answering with `handle(req)` -> { status, body }. */
async function serve(handle, body) {
  const server = http.createServer((req, res) => {
    const answer = handle(req);
    res.writeHead(answer.status, { "content-type": "application/json" });
    res.end(typeof answer.body === "string" ? answer.body : JSON.stringify(answer.body ?? {}));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    return await body(`http://127.0.0.1:${server.address().port}`);
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

/** The crates.io index as the plan reads it: a live version per line, 404 for a name never published, 500 for a registry fault. */
const index = (table) => (req) => {
  const match = /^\/ri\/gh\/([^/]+)$/.exec(req.url ?? "");
  const entry = match && table[match[1]];
  if (entry === 500) return { status: 500, body: "" };
  if (!entry) return { status: 404, body: "" };
  return { status: 200, body: entry.map((vers) => JSON.stringify({ name: match[1], vers, yanked: false })).join("\n") };
};

const evaluate = (text, ctx) => {
  const whole = /^\$\{\{\s*([\w.]+)\s*\}\}$/.exec(String(text));
  if (whole) {
    const value = whole[1].split(".").reduce((node, key) => node?.[key], ctx);
    if (value === undefined) throw new Error(`the test has no value for ${whole[1]}`);
    return String(value);
  }
  if (String(text).includes("${{")) throw new Error(`the test does not evaluate ${text}`);
  return String(text);
};

/** Runs one named step of a job as the runner would: bash -e with pipefail, its env as the file gives it, the test's values for the rest. */
async function runStep(doc, job, name, { cwd, inputs = {}, github = {}, matrix = {}, steps = {}, extra = {}, replace = [] }) {
  const step = stepNamed(doc.jobs[job], name);
  const ctx = { inputs: { ...INPUT_DEFAULTS, ...inputs }, github: { ...GITHUB_DEFAULTS, ...github }, matrix, steps };
  const runnerTemp = tmp("rk-runner-");
  const output = path.join(runnerTemp, "github-output");
  fs.writeFileSync(output, "");
  const bin = extra.bin;
  delete extra.bin;
  const jobEnv = Object.fromEntries(Object.entries(doc.jobs[job].env ?? {}).map(([k, v]) => [k, evaluate(v, ctx)]));
  const env = {
    ...jobEnv,
    PATH: bin ? `${bin}:${process.env.PATH}` : process.env.PATH, HOME: runnerTemp, RUNNER_TEMP: runnerTemp, GITHUB_OUTPUT: output,
    GITHUB_ENV: path.join(runnerTemp, "github-env"), GITHUB_REPOSITORY: REPOSITORY, GITHUB_ACTIONS: "true",
    GIT_CONFIG_NOSYSTEM: "1", GITHUB_SHA: ctx.github.sha, GITHUB_REF: ctx.github.ref, ...Object.fromEntries(Object.entries(step.env ?? {}).map(([k, v]) => [k, evaluate(v, ctx)])),
  };
  Object.assign(env, extra);
  let script = String(step.run);
  for (const [from, to] of replace) script = script.replaceAll(from, to);
  const file = path.join(tmp("rk-step-"), "step.sh");
  fs.writeFileSync(file, script);
  const result = await new Promise((resolve) => {
    const child = spawn("bash", ["--noprofile", "--norc", "-eo", "pipefail", file], { cwd, env });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk) => { stdout += chunk; });
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    child.on("close", (status) => resolve({ status, stdout, stderr }));
  });
  const outputs = Object.fromEntries(fs.readFileSync(output, "utf8").split("\n").filter(Boolean).map((line) => line.split(/=(.*)/s).slice(0, 2)));
  return { ...result, outputs, output: result.stdout + result.stderr };
}

const planCrates = (doc, fx, index_, inputs = {}) => serve(index(index_), (base) => runStep(doc, "plan", CRATES, {
  cwd: fx.dir, inputs: { commit: fx.sha, ...inputs }, extra: { bin: fx.bin }, replace: [["https://index.crates.io", base]],
}));
const linuxOnly = { name: "rightkit-fx-linux" };
const own = { name: "rightkit-fx-own", own: true };
const privateCrate = { name: "rightkit-fx-private", publish: [] };
const dependent = { name: "rightkit-fx-dep", deps: ["rightkit-fx-linux"] };
const ALL = [linuxOnly, own, privateCrate, dependent];
const LIVE = { "rightkit-fx-own": ["0.1.0"] };

test("a) the inputs: a check runs from any branch and a publication only from main, on linux, with its proof", async () => {
  const doc = load();
  const run = (inputs, github = {}) => runStep(doc, "plan", INPUTS, { cwd: ROOT, inputs, github });
  assert.equal((await run({ check_only: "true", system: "macos" }, { ref: "refs/heads/fix-x" })).status, 0, "a check from a branch passes");
  const branch = await run({ proof_runs: "7" }, { ref: "refs/heads/fix-x" });
  assert.equal(branch.status, 1);
  assert.match(branch.output, /publish from main/, "a publication from a branch is refused");
  const macos = await run({ proof_runs: "7", system: "macos" });
  assert.equal(macos.status, 1);
  assert.match(macos.output, /runs on linux/, "a publication on another system is refused");
  const noProof = await run({ proof_runs: "" });
  assert.equal(noProof.status, 1);
  assert.match(noProof.output, /proof_runs/, "a publication without its proof runs is refused");
  assert.equal((await run({ proof_runs: "7 8" })).status, 0, "a publication from main on linux with its proof runs passes");
});

test("a) the inputs: an unknown system and an unlisted width are refused, and an empty width is the default", async () => {
  const doc = load();
  const run = (inputs) => runStep(doc, "plan", INPUTS, { cwd: ROOT, inputs: { check_only: "true", ...inputs } });
  const unknown = await run({ system: "solaris" });
  assert.equal(unknown.status, 1);
  assert.match(unknown.output, /linux, macos or windows/);
  for (const width of ["0", "100", "x"]) assert.equal((await run({ parallel: width })).status, 1, `width ${width} is refused`);
  assert.equal((await run({ parallel: "" })).status, 0, "an empty width is the default");
  assert.equal((await run({ parallel: "20" })).status, 0);
  assert.equal((await run({ crates: "rightkit-a rightkit-a" })).status, 1, "a crate named twice is refused");
  assert.equal((await run({ commit: "abc" })).status, 1, "a short commit is refused");
});

test("b) the commit: a check needs no main, a publication needs a commit that is on main", async () => {
  const origin = tmp("rk-origin-");
  const bare = spawnSync("git", ["init", "-q", "--bare", "-b", "main", origin], { encoding: "utf8" });
  assert.equal(bare.status, 0);
  const work = tmp("rk-work-");
  git(work, "init", "-q", "-b", "main");
  fs.writeFileSync(path.join(work, "f.txt"), "one");
  git(work, "add", "-A");
  git(work, "commit", "-q", "-m", "on main");
  const onMain = git(work, "rev-parse", "HEAD");
  git(work, "remote", "add", "origin", origin);
  git(work, "push", "-q", "origin", "main");
  git(work, "checkout", "-q", "-b", "fix-x");
  fs.writeFileSync(path.join(work, "f.txt"), "two");
  git(work, "commit", "-q", "-am", "off main");
  const offMain = git(work, "rev-parse", "HEAD");
  const doc = load();
  const run = (commit, check) => runStep(doc, "plan", COMMIT_ON_MAIN, { cwd: work, inputs: { commit, check_only: check } });
  assert.equal((await run(offMain, "true")).status, 0, "a check of a commit off main passes");
  const refused = await run(offMain, "false");
  assert.equal(refused.status, 1);
  assert.match(refused.output, /is not on main/, "a publication of a commit off main is refused");
  assert.equal((await run(onMain, "false")).status, 0, "a publication of a commit on main passes");
});

test("d) the tools: a check tests its commit with the scripts of the branch it started from; a publication keeps the commit's", async () => {
  const work = tmp("rk-tools-");
  git(work, "init", "-q", "-b", "main");
  fs.mkdirSync(path.join(work, "scripts", "ci"), { recursive: true });
  fs.writeFileSync(path.join(work, "scripts", "ci", "tool.txt"), "old");
  git(work, "add", "-A");
  git(work, "commit", "-q", "-m", "old tools");
  const old = git(work, "rev-parse", "HEAD");
  fs.writeFileSync(path.join(work, "scripts", "ci", "tool.txt"), "new");
  git(work, "commit", "-q", "-am", "new tools");
  const branch = git(work, "rev-parse", "HEAD");
  git(work, "checkout", "-q", old);
  const doc = load();
  const tool = (check) => runStep(doc, "plan", TOOLS, { cwd: work, inputs: { check_only: check, commit: old }, github: { sha: branch } });
  assert.equal((await tool("true")).status, 0);
  assert.equal(fs.readFileSync(path.join(work, "scripts", "ci", "tool.txt"), "utf8"), "new", "a check runs the branch's tools");
  git(work, "checkout", "-q", old, "--", "scripts/ci");
  assert.equal((await tool("false")).status, 0);
  assert.equal(fs.readFileSync(path.join(work, "scripts", "ci", "tool.txt"), "utf8"), "old", "a publication keeps the commit's tools");
});

test("c) the crates: a crate the system does not list is refused by name; a check names its job as publish-proof reads it", async () => {
  const fx = fixture({ crates: ALL });
  const doc = load();
  const check = (crates, system) => planCrates(doc, fx, LIVE, { check_only: "true", crates, system });
  // A check leaves out a crate its system is not written for, names it, and is red only when nothing is left.
  const nothingLeft = await check("rightkit-fx-linux", "macos");
  assert.equal(nothingLeft.status, 1, "a check with nothing left for its system is red");
  assert.match(nothingLeft.output, /left out: rightkit-fx-linux is not written for macos/, "the crate is named as left out");
  assert.match(nothingLeft.output, /no crate is left to check on macos/, "red because nothing is left");
  const someLeft = await check("rightkit-fx-linux rightkit-fx-own", "macos");
  assert.equal(someLeft.status, 0, someLeft.output);
  assert.match(someLeft.output, /left out: rightkit-fx-linux is not written for macos/);
  assert.deepEqual(JSON.parse(someLeft.outputs.matrix).include.map((entry) => entry.crate), ["rightkit-fx-own"], "only the crate left is checked");
  // A publication does not ask for linux: a crate written for no linux is published from its own systems' proof, and the matrix says so.
  const fxMac = fixture({ crates: [{ name: "rightkit-fx-mac", platforms: ["darwin"] }] });
  const mac = await planCrates(doc, fxMac, {}, { crates: "rightkit-fx-mac", check_only: "false", new_names: "true" });
  assert.equal(mac.status, 0, mac.output);
  assert.deepEqual(JSON.parse(mac.outputs.matrix).include.map((e) => [e.crate, e.linux]), [["rightkit-fx-mac", false]]);
  const onLinux = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-linux", check_only: "false", new_names: "true" });
  assert.deepEqual(JSON.parse(onLinux.outputs.matrix).include.map((e) => [e.crate, e.linux]), [["rightkit-fx-linux", true]]);
  const linux = await check("rightkit-fx-linux", "linux");
  assert.equal(linux.status, 0);
  assert.equal(JSON.parse(linux.outputs.matrix).include[0].name, checkJobName("rightkit-fx-linux", "linux"));
  for (const system of ["macos", "windows"]) {
    const result = await check("rightkit-fx-own", system);
    assert.equal(result.status, 0, `a crate with own code for ${system} is checked there`);
    assert.equal(JSON.parse(result.outputs.matrix).include[0].name, checkJobName("rightkit-fx-own", system), "the job name is the one publish-proof reads");
  }
  const notPublishable = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-private" });
  assert.equal(notPublishable.status, 1);
  assert.match(notPublishable.output, /is not publishable/);
  const broken = await planCrates(doc, fx, { "rightkit-fx-linux": 500 }, { crates: "rightkit-fx-linux" });
  assert.equal(broken.status, 1, "a registry fault refuses");
  assert.match(broken.output, /HTTP 500/);
});

test("e) a live version is not refused: the uploader compares it, for a check and for a publication", async () => {
  const fx = fixture({ crates: ALL });
  const doc = load();
  const publication = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-own", check_only: "false" });
  assert.equal(publication.status, 0, "a live version goes on");
  assert.match(publication.stdout + publication.output, /uploader compares it/);
  assert.equal((await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-own", check_only: "true" })).status, 0);
});

test("e) the width: a check defaults to 20, a publication to 1, a named width is kept; a publication of dependent crates is one at a time", async () => {
  const fx = fixture({ crates: ALL });
  const doc = load();
  assert.equal((await planCrates(doc, fx, {}, { crates: "rightkit-fx-linux", check_only: "true" })).outputs.width, "20");
  assert.equal((await planCrates(doc, fx, {}, { crates: "rightkit-fx-linux", check_only: "false", new_names: "true" })).outputs.width, "1");
  assert.equal((await planCrates(doc, fx, {}, { crates: "rightkit-fx-linux", check_only: "false", parallel: "7", new_names: "true" })).outputs.width, "7");
  const dependent_ = await planCrates(doc, fx, {}, { crates: "rightkit-fx-linux rightkit-fx-dep", check_only: "false", parallel: "2", new_names: "true" });
  assert.equal(dependent_.status, 1);
  assert.match(dependent_.output, /publish with parallel=1/, "dependent crates are not published side by side");
  assert.equal((await planCrates(doc, fx, {}, { crates: "rightkit-fx-linux rightkit-fx-dep", check_only: "true", parallel: "2" })).status, 0, "a check may run dependent crates side by side");
});

test("e) a publication is one run: a crate that needs a crate of the run which is not live yet is refused, and a crate on ci/known-red.json is refused; a check is not bound by that list", async () => {
  const fx = fixture({ crates: ALL, knownRed: { linux: { "rightkit-fx-own": "stand-in reason" } } });
  const doc = load();
  const batch = (crates, check) => runStep(doc, "plan", BATCH, { cwd: fx.dir, inputs: { commit: fx.sha, crates, check_only: check } });
  const one = await batch("rightkit-fx-linux rightkit-fx-private", "false");
  assert.equal(one.status, 0, "independent crates are one batch");
  const two = await batch("rightkit-fx-linux rightkit-fx-dep", "false");
  assert.equal(two.status, 1, "a dependent crate whose needed crate is not live yet is refused");
  assert.match(two.output, /rightkit-fx-dep needs rightkit-fx-linux, which is not live yet/);
  const red = await batch("rightkit-fx-own", "false");
  assert.equal(red.status, 1, "a known-red crate is refused for a publication");
  assert.match(red.output, /known-red/);
  assert.equal((await batch("rightkit-fx-own", "true")).status, 0, "a check is not bound by the publication's list");
});

test("g) the queues: new_names holds for the whole run: every crate new, or none; a check queues by its run and never by name", async () => {
  const fx = fixture({ crates: ALL });
  const doc = load();
  const entries = (result) => JSON.parse(result.outputs.matrix).include;
  const unknown = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-linux rightkit-fx-dep", check_only: "false", new_names: "false" });
  assert.equal(unknown.status, 1, "a publication of a name the index does not know is refused without new_names");
  assert.match(unknown.output, /rightkit-fx-linux is new on crates.io: start it with new_names=true/);
  const other = { "rightkit-fx-own": ["0.0.9"] };
  const live = await planCrates(doc, fx, other, { crates: "rightkit-fx-linux rightkit-fx-own", check_only: "false", new_names: "true" });
  assert.equal(live.status, 1, "a publication with new_names refuses a name live with other versions only");
  assert.match(live.output, /rightkit-fx-own is already on crates.io: new_names=true takes only names never published, or the version being published \(0\.1\.0\)/);
  // A run started again after it stopped halfway: the name is live with the version being published, so it goes on under either mode
  // and the uploader compares the checksum.
  const interrupted = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-linux rightkit-fx-own", check_only: "false", new_names: "true" });
  assert.equal(interrupted.status, 0, interrupted.output);
  assert.match(interrupted.output, /rightkit-fx-own@0\.1\.0 is already on crates\.io: the uploader compares it/);
  const knownLive = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-own", check_only: "false", new_names: "false" });
  assert.equal(knownLive.status, 0, "a live name with its version goes on without new_names too");
  const both = await planCrates(doc, fx, { "rightkit-fx-own": ["0.0.9", "0.1.0"] }, { crates: "rightkit-fx-linux rightkit-fx-own", check_only: "false", new_names: "true" });
  assert.equal(both.status, 0, both.output);
  const asked = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-linux rightkit-fx-dep", check_only: "false", new_names: "true" });
  assert.equal(asked.status, 0, asked.output);
  assert.deepEqual(entries(asked).map((e) => Object.keys(e).sort()), [["crate", "linux", "name"], ["crate", "linux", "name"]], "the matrix holds no queue field: the crate, its name and whether it has linux");
  const known = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-own", check_only: "false", new_names: "false" });
  assert.equal(known.status, 0, "a publication of a live name without new_names passes");
  const checked = await planCrates(doc, fx, LIVE, { crates: "rightkit-fx-linux rightkit-fx-own", check_only: "true", new_names: "true" });
  assert.equal(checked.status, 0, "a check is not bound by new_names");
});

test("f) the proof is read in the plan: every crate's proof runs there, a refusal names every crate without proof, and a publishing job only prints the run ids", async () => {
  const fx = fixture({ crates: ALL });
  const doc = load();
  const passed = (name, conclusion = "success") => ({ name, conclusion });
  const OWN_JOBS = ["check (rightkit-fx-own)", "check (rightkit-fx-own, macos)", "check (rightkit-fx-own, windows)"].map((n) => passed(n));
  const runs = {
    7: { head_sha: fx.sha, title: "rightkit-fx-linux rightkit-fx-own", jobs: [passed("check (rightkit-fx-linux)"), ...OWN_JOBS] },
    8: { head_sha: fx.sha, title: "rightkit-fx-linux rightkit-fx-own", jobs: [passed("check (rightkit-fx-linux)", "failure"), passed("check (rightkit-fx-own)")] },
  };
  const github = (req) => {
    const match = /^\/repos\/bogusyogi\/rightkit\/actions\/runs\/(\d+)(\/jobs)?/.exec(req.url ?? "");
    const run = match && runs[match[1]];
    if (!run) return { status: 404, body: { message: "Not Found" } };
    if (match[2]) return { status: 200, body: { total_count: run.jobs.length, jobs: run.jobs } };
    return { status: 200, body: { id: Number(match[1]), head_sha: run.head_sha, path: ".github/workflows/publish-crate-owner.yml", repository: { full_name: REPOSITORY }, display_title: `publish-crate-owner check @ ${fx.sha}: rightkit-fx-linux rightkit-fx-own` } };
  };
  await serve(github, async (api) => {
    const matrix = JSON.stringify({ include: ["rightkit-fx-linux", "rightkit-fx-own"].map((crate) => ({ crate, name: `check (${crate})`, linux: true })) });
    const plan = (proofRuns) => runStep(doc, "plan", PROVEN, {
      cwd: fx.dir,
      inputs: { commit: fx.sha, crates: "rightkit-fx-linux rightkit-fx-own", check_only: "false", new_names: "true", proof_runs: proofRuns },
      github: { token: "stand-in-token" }, steps: { crates: { outputs: { matrix } } }, extra: { bin: fx.bin, GITHUB_API_URL: api },
    });
    // A check asks for no proof: the matrix goes on as it is.
    const checking = await runStep(doc, "plan", PROVEN, { cwd: fx.dir, inputs: { commit: fx.sha, crates: "rightkit-fx-linux rightkit-fx-own", check_only: "true", proof_runs: "" }, github: { token: "stand-in-token" }, steps: { crates: { outputs: { matrix } } }, extra: { bin: fx.bin, GITHUB_API_URL: "http://127.0.0.1:9" } });
    assert.equal(checking.status, 0, checking.output);
    assert.equal(checking.outputs.matrix, matrix, "a check keeps its matrix");
    // Every crate has its proof in one run: the plan gives each crate its run ids, and the matrix carries them.
    const pass = await plan("7");
    assert.equal(pass.status, 0, pass.output);
    assert.deepEqual(JSON.parse(pass.outputs.matrix).include.map((entry) => [entry.crate, entry.runs]), [["rightkit-fx-linux", "7"], ["rightkit-fx-own", "7"]]);
    assert.match(pass.output, /proof rightkit-fx-linux: runs 7/, "the plan prints the run ids of each crate");
    // Run 8 holds no passed check of either crate on every system: the plan is red, and names both crates that lack a proof.
    const refused = await plan("8");
    assert.equal(refused.status, 1, "a crate without proof makes the plan red");
    assert.match(refused.output, /no proof for 2 of 2 crates \(rightkit-fx-linux, rightkit-fx-own\); nothing is published/, "every crate that lacks a proof is named");
    assert.ok(!refused.outputs.matrix, "no matrix is given to the publishing jobs");
    // A publishing job prints the run ids the plan named, and is red without them.
    const printed = await runStep(doc, "publish", PROOF, { cwd: fx.dir, matrix: { crate: "rightkit-fx-linux", runs: "7" } });
    assert.equal(printed.status, 0, printed.stderr);
    assert.match(printed.stdout, /rightkit-fx-linux: proof runs 7/);
    const none = await runStep(doc, "publish", PROOF, { cwd: fx.dir, matrix: { crate: "rightkit-fx-linux", runs: "" } });
    assert.equal(none.status, 1, "a publishing job with no run id is red");
  });
});

// GitHub keeps one running and one waiting job per concurrency group: a job whose matrix entries share a group cancels most of them.
// A job with a matrix may queue only by a group that holds a value of its own entry.
test("no job with a matrix queues its entries in one group", () => {
  const files = fs.readdirSync(FOLDER).filter((f) => /\.ya?ml$/.test(f));
  const shared = [];
  for (const file of files) {
    const doc = parseYaml(fs.readFileSync(FOLDER + file, "utf8"));
    for (const [name, job] of Object.entries(doc.jobs ?? {})) {
      if (job.strategy === undefined || job.concurrency === undefined) continue;
      if (!/\$\{\{\s*matrix\./.test(String(job.concurrency.group ?? ""))) shared.push(`${file} ${name}`);
    }
  }
  assert.deepEqual(shared, [], "a job with a matrix has no concurrency group of its own, or one that holds the entry");
});

test("a list that may be empty is written for the Mac's Bash 3.2, where an empty one ends the script", () => {
  for (const file of ["publish-crate-owner.yml", "publish-npm-owner.yml"]) {
    const text = fs.readFileSync(path.join(ROOT, ".github", "workflows", file), "utf8");
    const bare = text.split("\n").filter((line) => /(?<!\+)"\$\{(?:args|display)\[@\]\}"/.test(line));
    assert.deepEqual(bare, [], file);
  }
});

// ---- only, the lint's rows, and the title (added with the check's per-row lint) ----

/** A scratch tree: a row printer that prints two rows, and a stand-in for the build tool that logs each call and fails as the environment says. */
function lintFixture() {
  const dir = tmp("rk-lint-");
  fs.mkdirSync(path.join(dir, "scripts", "ci"), { recursive: true });
  fs.writeFileSync(path.join(dir, "scripts", "ci", "linux-feature-rows.mjs"), 'process.stdout.write("test\\ntest --features x\\n");\n');
  // The count of the tests that ran, and the crate whose sources hold a test: a run that prints no result is red, as the count says.
  for (const file of ["test-count.mjs", "check-systems.mjs"]) fs.copyFileSync(path.join(ROOT, "scripts", "ci", file), path.join(dir, "scripts", "ci", file));
  fs.mkdirSync(path.join(dir, "crates", "rightkit-fx-linux", "src"), { recursive: true });
  fs.writeFileSync(path.join(dir, "crates", "rightkit-fx-linux", "src", "lib.rs"), "#[test]\nfn works() {}\n");
  const bin = path.join(dir, "bin");
  fs.mkdirSync(bin);
  fs.writeFileSync(path.join(bin, "cargo"), [
    "#!/usr/bin/env bash",
    "# A stand-in for the build tool: it logs each call and fails as the test's environment says.",
    'printf \'%s\\n\' "$*" >> "$CARGO_LOG"',
    'if [ -n "${CARGO_MISSING:-}" ]; then echo "cargo: command not found" >&2; exit 127; fi',
    'case "$1" in',
    '  clippy) if [ -n "${FAIL_CLIPPY:-}" ]; then echo "error: lint failed"; exit 101; fi ;;',
    '  test)',
    '    if [ -n "${FAIL_DISK:-}" ]; then echo "error: No space left on device (os error 28)" >&2; exit 101; fi',
    '    args=("$@"); n=${#args[@]}',
    '    if [ "$n" -ge 2 ] && [ "${args[n-2]}" = -- ]; then',
    '      count=0; case " ${KNOWN_TESTS:-} " in *" ${args[n-1]} "*) count=1 ;; esac',
    '      echo "running $count tests"',
    '    else',
    '      echo "running 1 test"',
    '    fi',
    '    if [ -n "${FAIL_TEST:-}" ] && [[ " $* " == *" $FAIL_TEST "* ]]; then echo "test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out"; exit 101; fi',
    '    if [ -z "${NO_RESULT:-}" ]; then echo "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"; fi',
    "    ;;",
    "esac",
    "",
  ].join("\n"), { mode: 0o755 });
  const log = path.join(dir, "calls.log");
  fs.writeFileSync(log, "");
  return { dir, bin, log };
}
const lintRun = (doc, fx, env = {}, inputs = {}) => runStep(doc, "check", LINT, {
  cwd: fx.dir, inputs: { ...inputs }, matrix: { crate: "rightkit-fx-linux" },
  extra: { bin: fx.bin, CARGO_LOG: fx.log, ...env },
});
const calls = (fx) => fs.readFileSync(fx.log, "utf8").split("\n").filter(Boolean);
const reds = (output) => output.split("\n").filter((line) => line.startsWith("red: "));

test("only: the inputs take test names of letters, digits, _ and : separated by single spaces, for a check alone", async () => {
  const doc = load();
  const run = (inputs, github = {}) => runStep(doc, "plan", INPUTS, { cwd: ROOT, inputs, github });
  const branch = { ref: "refs/heads/fix-x" };
  assert.equal((await run({ check_only: "true", only: "alpha beta:gamma_1" }, branch)).status, 0, "names of the allowed form pass");
  assert.equal((await run({ check_only: "true", only: "" }, branch)).status, 0, "empty is the default and passes");
  const bad = await run({ check_only: "true", only: "a;b" }, branch);
  assert.equal(bad.status, 1);
  assert.match(bad.output, /only must be test names/, "a name with a symbol is refused");
  const doubled = await run({ check_only: "true", only: "a  b" }, branch);
  assert.equal(doubled.status, 1, "two spaces between names are refused");
  const publication = await run({ proof_runs: "7", only: "alpha" });
  assert.equal(publication.status, 1);
  assert.match(publication.output, /only is for a check/, "only is refused for a publication");
});

test("only: a check's title says only after its commit, and publish-proof's title form cannot read it as a full check", () => {
  const source = fs.readFileSync(path.join(ROOT, "scripts", "ci", "publish-proof.mjs"), "utf8");
  const literal = /^const CHECK_TITLE = (\/.+\/);$/m.exec(source);
  assert.ok(literal, "publish-proof.mjs keeps its check title in CHECK_TITLE");
  const checkTitle = new Function(`return ${literal[1]};`)();
  const sha = SHA("c");
  assert.equal(checkTitle.test(`publish-crate-owner check @ ${sha}: rightkit-fx-linux`), true, "a full check's title is read");
  assert.equal(checkTitle.test(`publish-crate-owner check @ ${sha} only: rightkit-fx-linux`), false, "an only check's title is not");
});

test("title: 206 names leave the kind and the commit in the first 120 characters of the run's title", () => {
  const doc = load();
  const sha = SHA("d");
  const names = Array.from({ length: 206 }, (_, i) => `rightkit-crate-${String(i).padStart(3, "0")}`).join(" ");
  // The run-name expression with its inputs filled in: the kind, the commit, the only marker, then the names.
  const expand = (only) => doc["run-name"]
    .replace("${{ inputs.check_only && 'check' || 'publish' }}", "check")
    .replace("${{ inputs.commit }}", sha)
    .replace("${{ inputs.only != '' && ' only' || '' }}", only ? " only" : "")
    .replace("${{ inputs.crates }}", names);
  for (const title of [expand(false), expand(true)]) {
    assert.ok(title.length > 512, "the list is long enough that GitHub cuts the title at 512 characters");
    assert.ok(title.slice(0, 120).includes(`publish-crate-owner check @ ${sha}`), "the kind and the commit are within 120 characters");
    assert.ok(title.endsWith(names), "the names follow");
  }
  assert.equal(expand(true).slice(0, 120).includes(`check @ ${sha} only`), true, "an only check says only after the commit");
});

test("lint: a red clippy does not stop the tests; every row runs and the step ends red with one line per red", async () => {
  const doc = load();
  const fx = lintFixture();
  const result = await lintRun(doc, fx, { FAIL_CLIPPY: "1" });
  assert.equal(result.status, 1);
  assert.deepEqual(reds(result.output), ["red: clippy", "red: clippy --features x"], "one line per red row");
  assert.equal(calls(fx).filter((line) => line.startsWith("test ")).length, 2, "both test rows ran after their clippy was red");
  assert.equal(result.outputs.reached, "true", "the lint reached its end");
});

test("lint: a full run in which no test prints a result is red with its line, because the crate's sources hold a test", async () => {
  const doc = load();
  const fx = lintFixture();
  const result = await lintRun(doc, fx, { NO_RESULT: "1" });
  assert.equal(result.status, 1);
  assert.deepEqual(reds(result.output), ["red: no test ran on linux"], "the count is red: the sources hold a test and none ran");
  assert.equal(result.outputs.reached, "true", "the step reaches its end and names the red");
});

test("lint: one failing test program does not hide the others; the red row is named", async () => {
  const doc = load();
  const fx = lintFixture();
  const result = await lintRun(doc, fx, { FAIL_TEST: "x" });
  assert.equal(result.status, 1);
  assert.deepEqual(reds(result.output), ["red: test --features x"]);
  assert.equal(calls(fx).filter((line) => line.startsWith("test ")).length, 2, "the row after the red one ran too");
});

test("lint: a missing build tool and a full disk are no result: they end the step at once with their own text", async () => {
  const doc = load();
  const missing = lintFixture();
  const absent = await lintRun(doc, missing, { CARGO_MISSING: "1" });
  assert.equal(absent.status, 1);
  assert.match(absent.output, /no result: exit 127/);
  assert.equal(calls(missing).length, 1, "nothing ran after the first call");
  assert.deepEqual(reds(absent.output), [], "no red line: it is no result");
  assert.equal(absent.outputs.reached, undefined, "the step did not reach its end");
  const full = lintFixture();
  const disk = await lintRun(doc, full, { FAIL_DISK: "1" });
  assert.equal(disk.status, 1);
  assert.match(disk.output, /no result: the disk is full/);
  assert.equal(calls(full).filter((line) => line.startsWith("test ")).length, 1, "the test row that ran was the last");
});

test("lint: only runs the named tests with each row's features, leaves clippy out, and a name that runs no test is red", async () => {
  const doc = load();
  const fx = lintFixture();
  const result = await lintRun(doc, fx, { KNOWN_TESTS: "alpha" }, { only: "alpha gamma" });
  assert.equal(result.status, 1);
  assert.deepEqual(reds(result.output), ["red: test gamma matched no test", "red: test --features x gamma matched no test"]);
  const lines = calls(fx);
  assert.equal(lines.some((line) => line.startsWith("clippy")), false, "clippy is left out");
  assert.equal(lines.length, 4, "each of the two rows runs each of the two names");
  assert.ok(lines.every((line) => /^test .*-- (alpha|gamma)$/.test(line)), "every call is a test named by a filter");
});

test("lint: an only check whose names all run is green and reaches its end", async () => {
  const doc = load();
  const fx = lintFixture();
  const result = await lintRun(doc, fx, { KNOWN_TESTS: "alpha" }, { only: "alpha" });
  assert.equal(result.status, 0, result.output);
  assert.deepEqual(reds(result.output), []);
  assert.equal(result.outputs.reached, "true");
});
