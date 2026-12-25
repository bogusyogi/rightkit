// publish-crate-owner publishes the exact crates and commit the owner names, each after its own Linux qualification. Every mutation is a
// way that could be undone. The last test keeps out of the folder a workflow that can only fail, as qualify-direct.yml did.
import assert from "node:assert/strict";
import fs from "node:fs";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parseYaml } from "./workflow-yaml.mjs";
const FOLDER = fileURLToPath(new URL("../../.github/workflows/", import.meta.url));
const load = () => parseYaml(fs.readFileSync(`${FOLDER}publish-crate-owner.yml`, "utf8"));
const text = (job) => (job.steps ?? []).map((s) => String(s.run ?? "")).join("\n");
export function assertCrateOwnerDoc(doc) {
  const { plan, publish, check } = doc.jobs;
  assert.deepEqual(Object.keys(doc.jobs), ["plan", "publish", "check"]);
  assert.equal(doc.concurrency.group, "${{ inputs.check_only && format('publish-check-{0}', github.run_id) || 'publish' }}", "a publish queues; a check does not hold the queue");
  assert.equal(String(doc.on.workflow_dispatch.inputs.check_only.default), "false", "a run publishes unless asked only to check");
  assert.equal(publish.if, "${{ !inputs.check_only }}");
  assert.equal(check.if, "${{ inputs.check_only }}");
  assert.equal(check.needs, "plan");
  assert.equal(check.environment, undefined);
  assert.doesNotMatch(JSON.stringify(check), /secrets\.|owner-upload/, "a check run holds no token and uploads nothing");
  assert.deepEqual(check.steps.slice(0, -1), publish.steps.slice(0, check.steps.length - 1), "a check run prepares, lints and tests as a publish does");
  assert.match(String(check.steps.at(-2).run), /cargo test --locked/);
  assert.equal(check.steps.at(-1).run, 'node scripts/ci/check-pack.mjs "$CRATE"');
  assert.deepEqual(doc.permissions, { contents: "read" });
  assert.equal(publish.needs, "plan");
  assert.equal(publish.environment, "release");
  assert.equal(String(doc.on.workflow_dispatch.inputs.parallel.default), "1", "one crate at a time unless asked, so a dependency is in the index first");
  assert.equal(publish.strategy["max-parallel"], "${{ fromJSON(inputs.parallel) }}");
  assert.equal(publish.strategy["fail-fast"], "${{ inputs.parallel == '1' }}", "one at a time, a refused crate stops the ones after it");
  for (const job of [plan, publish, check]) {
    assert.equal(job["continue-on-error"], undefined);
    for (const step of job.steps) {
      assert.equal(step["continue-on-error"], undefined);
      assert.equal(step.if, undefined, "no step is skipped");
      assert.doesNotMatch(String(step.run ?? ""), /\$\{\{/, "inputs reach a script through env only");
    }
    assert.ok(job.steps.some((s) => String(s.uses ?? "").startsWith("actions/checkout@") && s.with.ref === "${{ inputs.commit }}" && String(s.with["persist-credentials"]) === "false"));
  }
  const checks = text(plan);
  assert.match(checks, /\^\[0-9a-f\]\{40\}\$/);
  assert.match(checks, /\^rightkit-\[a-z0-9-\]\+/);
  assert.match(checks, /merge-base --is-ancestor "\$COMMIT" origin\/main \|\| \{ .*exit 1; \}/);
  assert.match(checks, /is not publishable"; exit 1/);
  assert.match(checks, /is already on crates\.io"; exit 1/);
  assert.match(checks, /\[\[ "\$PARALLEL" =~ \^\[1-9\]\[0-9\]\?\$ \]\] \|\| \{ .*exit 1; \}/);
  assert.match(checks, /select\(\.kind != "dev"\)/);
  assert.match(checks, /test -z "\$needs" \|\| \{ .*publish with parallel=1"; exit 1; \}/);
  const run = text(publish);
  const order = ["cargo clippy --locked", "cargo test --locked", "cargo package --locked", "cargo check --locked", "owner-upload.mjs"].map((s) => run.indexOf(s));
  assert.ok(order.every((at, i) => at >= 0 && (i === 0 || at > order[i - 1])), "lint, test, package, check the archive, upload");
  assert.match(run, /-- -D warnings/);
  assert.ok(run.indexOf("chrome-linux-sandbox.mjs") > run.indexOf("node scripts/ci/provision-chrome.mjs") && run.indexOf("chrome-linux-sandbox.mjs") < run.indexOf("cargo test --locked"), "the pinned Chrome and its sandbox are in place before the tests");
  assert.doesNotMatch(JSON.stringify(doc), /no-sandbox/);
  assert.ok(run.includes("kernel.core_pattern=core") && run.indexOf("ulimit -c 0") > 0 && run.indexOf("ulimit -c 0") < run.indexOf("cargo test --locked"), "a crashed process is not held for a core dump");
  assert.ok(run.includes('[ "$CRATE" != rightkit-tauri-shell ] || display=(xvfb-run -a)') && run.includes('"${display[@]}" cargo test --locked'), "tests that open real windows get a display");
  assert.ok(run.includes('RIGHTKIT_CHROME_FOR_TESTING_ROOT="$HOME/.local/share/Orthic Labs/shared/chrome-for-testing"'), "Chrome goes where a default build looks");
  assert.ok(fs.readFileSync(new URL("../../crates/rightkit-browser/src/config.rs", import.meta.url), "utf8").includes('app_data.join("Orthic Labs/shared/chrome-for-testing")'), "that is still the crate\'s managed folder");
  assert.match(run, /rust-toolchain\.toml/);
  assert.match(run, /\.target_directory/);
  assert.ok(run.includes('cargo package --locked --manifest-path "$manifest" --target-dir "$target"'));
  assert.ok(run.includes('archive="$target/package/$CRATE-$version.crate"'));
  assert.ok(run.includes('extracted="$target/package/$CRATE-$version"'));
  assert.doesNotMatch(JSON.stringify([doc.env ?? null, plan, publish.env]), /secrets\./, "no secret outside a publish step");
  const holders = publish.steps.filter((s) => /secrets\./.test(JSON.stringify(s)));
  assert.equal(holders.length, 1);
  assert.equal(holders[0], publish.steps.at(-1));
  assert.equal(holders[0].run, 'node scripts/ci/owner-upload.mjs "$RUNNER_TEMP/owner-publish" "$CRATE"', "only the uploader runs beside the token");
  return true;
}
test("the committed publish-crate-owner workflow holds its contract", () => {
  assert.equal(assertCrateOwnerDoc(load()), true);
});
const step = (job, pattern) => job.steps.find((s) => pattern.test(String(s.run ?? "")));
const mutations = [
  ["a crashed renderer waits for a core dump", (d) => { for (const job of [d.jobs.publish, d.jobs.check]) { const s = step(job, /cargo test/); s.run = s.run.replace("ulimit -c 0", ""); } }],
  ["the window tests lose their display", (d) => { for (const job of [d.jobs.publish, d.jobs.check]) { const s = step(job, /cargo test/); s.run = s.run.replace('"${display[@]}" ', ""); } }],
  ["the tests run without the pinned Chrome", (d) => { for (const job of [d.jobs.publish, d.jobs.check]) job.steps = job.steps.filter((s) => !/provision-chrome/.test(String(s.run ?? ""))); }],
  ["a check run takes the token", (d) => { d.jobs.check.env.CARGO_REGISTRY_TOKEN = "${{ secrets.CARGO_REGISTRY_TOKEN }}"; }],
  ["a check run uploads", (d) => { d.jobs.check.steps.at(-1).run += "\nnode scripts/ci/owner-upload.mjs x y"; }],
  ["a check run holds the publish queue", (d) => { d.concurrency.group = "publish"; }],
  ["a check also publishes", (d) => { delete d.jobs.publish.if; }],
  ["a check skips the tests", (d) => { d.jobs.check.steps = d.jobs.check.steps.filter((s) => !/cargo test/.test(String(s.run ?? ""))); }],
  ["the token reaches the whole job", (d) => { d.jobs.publish.env.CARGO_REGISTRY_TOKEN = "${{ secrets.CARGO_REGISTRY_TOKEN }}"; }],
  ["the token reaches the tests", (d) => { step(d.jobs.publish, /cargo test/).env = { T: "${{ secrets.CARGO_REGISTRY_TOKEN }}" }; }],
  ["crates publish side by side", (d) => { d.jobs.publish.strategy["max-parallel"] = "4"; }],
  ["crates publish side by side unasked", (d) => { d.on.workflow_dispatch.inputs.parallel.default = "4"; }],
  ["a refused crate no longer stops the ones after it", (d) => { d.jobs.publish.strategy["fail-fast"] = "false"; }],
  ["dependent crates publish side by side", (d) => { const s = step(d.jobs.plan, /is already on crates/); s.run = s.run.replace('test -z "$needs"', 'echo'); }],
  ["parallel is not checked", (d) => { const s = step(d.jobs.plan, /refs\/heads\/main/); s.run = s.run.replace('[[ "$PARALLEL"', 'true "$PARALLEL"'); }],
  ["the tests go", (d) => { const s = step(d.jobs.publish, /cargo test/); s.run = s.run.replace("cargo test", "cargo build"); }],
  ["lint findings pass", (d) => { const s = step(d.jobs.publish, /cargo clippy/); s.run = s.run.replace("-- -D warnings", ""); }],
  ["a failed test is ignored", (d) => { step(d.jobs.publish, /cargo test/)["continue-on-error"] = "true"; }],
  ["the archive is read from the member directory instead of Cargo's target", (d) => {
    const s = step(d.jobs.publish, /cargo package/);
    s.run = s.run.replace('archive="$target/package/', 'archive="$PWD/crates/$CRATE/target/package/');
  }],
  ["the archive is not checked", (d) => { const s = step(d.jobs.publish, /cargo check/); s.run = s.run.replace("cargo check --locked", "echo"); }],
  ["any commit publishes", (d) => { d.jobs.plan.steps = d.jobs.plan.steps.filter((s) => !/is-ancestor/.test(String(s.run ?? ""))); }],
  ["an input lands in a script", (d) => { d.jobs.plan.steps[0].run += "\necho ${{ inputs.crates }}"; }],
  ["the release environment goes", (d) => { delete d.jobs.publish.environment; }],
];
for (const [name, mutate] of mutations) {
  test(`mutation: ${name} fails the contract`, () => {
    const doc = load();
    mutate(doc);
    assert.throws(() => assertCrateOwnerDoc(doc));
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
