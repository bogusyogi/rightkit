// orthic#36 item 138 (GC-T25, G16, G17): .github/workflows/ci.yml can be started by the RustRight gate, which sends
// request_id, expected_sha and expected_tree and nothing else. A gate start verifies the commit's own diff, never every
// unit; the fixture admission (units + compile_proof + claim) is retired (it verified signed broker receipts); its jobs end inside 60 minutes.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { assertGateStartFits, fitNpmJobsToWave, gateStartEstimate, gateStartProblem, gateStartWaveProblem, matrixMaxParallel, planHost, requiredShardCommands, resolveDispatchRequest, selectionArgs } from "./shards.mjs";
import { crateWorkspaces, pathDependencies, reverseDependents } from "../../packages/release/crate-workspaces.mjs";
import { parseYaml } from "./workflow-yaml.mjs";
import { GATE_COMMIT } from "../../packages/release/gate/gate-pin.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
const CI_TEXT = fs.readFileSync(path.join(ROOT, ".github/workflows/ci.yml"), "utf8");
const CI = parseYaml(CI_TEXT);
const sha = "a".repeat(40);
const tree = "b".repeat(40);
const parent = "c".repeat(40);
const read = () => { throw new Error("a gate start reads no file"); };

test("a dispatch with expected_tree and no unit selector is a gate start; with a selector it is the fixture path, unchanged", () => {
  assert.deepEqual(resolveDispatchRequest({ expectedTree: tree, read }), { kind: "gate", tree });
  assert.deepEqual(resolveDispatchRequest({ units: "", unitsFile: "", exceptionId: "", expectedTree: ` ${tree} `, read }), { kind: "gate", tree });
  const fixture = { kind: "select", tokens: "rust:rightkit-decimal", source: "units" };
  assert.deepEqual(resolveDispatchRequest({ units: "rust:rightkit-decimal", read }), fixture);
  assert.deepEqual(resolveDispatchRequest({ units: "rust:rightkit-decimal", expectedTree: tree, read }), fixture, "a selector decides, whatever expected_tree holds");
});

test("a dispatch with neither a selector nor a tree is refused as before, and a malformed tree is no gate start", () => {
  assert.throws(() => resolveDispatchRequest({ read }), /exactly one of units, units_file or all_units_exception \(got none\); CI never defaults to every unit/);
  assert.throws(() => resolveDispatchRequest({ units: "rust:a", unitsFile: "ci/units/x.json", expectedTree: tree, read }), /exactly one of/);
  for (const bad of ["b".repeat(39), "B".repeat(40), "main", `${tree}\n--all`]) assert.throws(() => resolveDispatchRequest({ expectedTree: bad, read }), /expected_tree must be/, bad);
});

test("a gate start selects the diff from the commit's parent and can never select every unit", () => {
  const request = { kind: "gate", tree };
  const chosen = selectionArgs({ event: "workflow_dispatch", request, parent });
  assert.deepEqual(chosen.args, ["--base", parent]);
  assert.match(chosen.how, /gate start/);
  assert.ok(!chosen.args.includes("--all"));
  // A last-green base is not read for it (the first gate start, item 138 (1)).
  assert.deepEqual(selectionArgs({ event: "workflow_dispatch", request, parent, base: sha }).args, ["--base", parent]);
  for (const none of [null, "", "HEAD^", sha.slice(1)]) assert.throws(() => selectionArgs({ event: "workflow_dispatch", request, parent: none }), /refusing to run every unit/);
});

test("a gate start goes on only when the checkout, the run's commit and both inputs agree", () => {
  const ok = { head: sha, headTree: tree, githubSha: sha, expectedSha: sha, expectedTree: tree };
  assert.equal(gateStartProblem(ok), null);
  assert.match(gateStartProblem({ ...ok, headTree: parent }), /tree is c{40}, not expected_tree b{40}/);
  assert.match(gateStartProblem({ ...ok, head: parent }), /checkout is c{40}, not expected_sha/);
  assert.match(gateStartProblem({ ...ok, githubSha: parent }), /started on c{40}, not on expected_sha/);
  assert.match(gateStartProblem({ ...ok, expectedSha: "" }), /needs expected_sha and expected_tree/);
  assert.match(gateStartProblem({ ...ok, expectedTree: undefined }), /needs expected_sha and expected_tree/);
  assert.match(gateStartProblem({ ...ok, head: "" }), /cannot be read/);
});

test("a gate start's matrix ends inside one wave: more planned jobs than max-parallel is refused, naming the job and both numbers", () => {
  assert.equal(gateStartWaveProblem({ job: "closure-macos", planned: 2, maxParallel: 2 }), null);
  assert.equal(gateStartWaveProblem({ job: "shards-macos", planned: 0, maxParallel: 5 }), null);
  assert.match(gateStartWaveProblem({ job: "closure-macos", planned: 4, maxParallel: 2 }), /closure-macos is planned with 4 jobs but max-parallel is 2.*G16/);
  // A second pair of values: a hard-coded number would pass one pair and fail the other.
  assert.equal(gateStartWaveProblem({ job: "shards-windows", planned: 12, maxParallel: 12 }), null);
  assert.match(gateStartWaveProblem({ job: "shards-windows", planned: 13, maxParallel: 12 }), /shards-windows is planned with 13 jobs but max-parallel is 12/);
  // A matrix with no integer max-parallel cannot hold a gate start to one wave.
  for (const bad of [undefined, "5", 0, 2.5]) assert.match(gateStartWaveProblem({ job: "closure-windows", planned: 1, maxParallel: bad }), /closure-windows has no integer max-parallel/);
});

test("ci.yml: all four matrices carry an integer max-parallel, and ci-plan reads those values through matrixMaxParallel", () => {
  const values = { windows: { shards: 13, closure: 4 }, macos: { shards: 6, closure: 3 } };
  for (const key of ["windows", "macos"]) {
    const read = matrixMaxParallel(CI, key);
    for (const kind of ["shards", "closure"]) {
      const written = CI.jobs[`${kind}-${key}`].strategy["max-parallel"];
      assert.match(String(written), /^[1-9]\d*$/, `${kind}-${key}`);
      assert.equal(read[kind], Number(written));
    }
    assert.deepEqual(read, values[key]);
  }
  assert.deepEqual(matrixMaxParallel({ jobs: {} }, "macos"), { shards: undefined, closure: undefined });
  // ci-plan cuts both matrices of every runner to it on every run, refuses what still does not fit on a gate start only, and takes the values from ci.yml.
  const source = fs.readFileSync(path.join(ROOT, "scripts/ci/ci-plan.mjs"), "utf8");
  assert.match(source, /const limits = matrixMaxParallel\(workflow, runner\.key\);\s*const plan = planHost\(\{[^}]*maxJobs: limits \}\)/);
  assert.match(source, /if \(gateStart\) assertGateStartFits\(\{ workflow, key: runner\.key, plan \}\)/);
  assert.match(source, /parseYaml\(fs\.readFileSync\(path\.join\(ROOT, "\.github\/workflows\/ci\.yml"\)/);
});

test("ci-plan's G16 estimate line is computed from ci.yml's gate-start limits, not written down", () => {
  const estimate = gateStartEstimate(CI);
  assert.equal(estimate.text, "G16 estimate (job limits; queue time not counted): guard 1 + plan 4 + hygiene 4 + native 46 + summary 5 = 60 minutes");
  // Changing a limit in the workflow changes the line.
  const longer = structuredClone(CI);
  longer.jobs["closure-macos"]["timeout-minutes"] = "${{ needs.plan.outputs.gate_start == 'true' && 47 || 60 }}";
  assert.match(gateStartEstimate(longer).text, /native 47 \+ summary 5 = 61 minutes$/);
  const source = fs.readFileSync(path.join(ROOT, "scripts/ci/ci-plan.mjs"), "utf8");
  assert.match(source, /if \(gateStart\) summary\.push\("", gateStartEstimate\(workflow\)\.text\)/);
});

test("G16 estimate: the longest chain beside hygiene + native counts, and the line names it (ownership and publish-route are parallel to the native matrices)", () => {
  const base = gateStartEstimate(CI);
  assert.equal(base.beside, 50); assert.equal(base.longest, "hygiene + native");
  const slowOwnership = structuredClone(CI);
  slowOwnership.jobs.ownership["timeout-minutes"] = 60;
  const a = gateStartEstimate(slowOwnership);
  assert.equal(a.total, 1 + 4 + 60 + 5);
  assert.equal(a.text, "G16 estimate (job limits; queue time not counted): guard 1 + plan 4 + ownership 60 + summary 5 = 70 minutes");
  const slowRoute = structuredClone(CI);
  slowRoute.jobs["publish-route"]["timeout-minutes"] = 55;
  const b = gateStartEstimate(slowRoute);
  assert.equal(b.total, 1 + 4 + 55 + 5);
  assert.match(b.text, /plan 4 \+ publish-route 55 \+ summary 5 = 65 minutes$/);
  // Hygiene and native still add: lengthening hygiene alone moves the total by the same amount.
  const slowHygiene = structuredClone(CI);
  slowHygiene.jobs.hygiene["timeout-minutes"] = "${{ needs.plan.outputs.gate_start == 'true' && 9 || 45 }}";
  assert.equal(gateStartEstimate(slowHygiene).total, base.total + 5);
});

// ci-plan's shard sizing and ci.yml's max-parallel agree (orthic#36 RK-06; G16): npm jobs have no cache key, so they are merged to fit one wave.
const manyNpm = (count) => Array.from({ length: count }, (_, i) => `packages/pkg-${String(i).padStart(2, "0")}`);
const tokensOf = (jobs) => jobs.flatMap((job) => job.tokens.split(" ")).sort();

test("planHost deals closure jobs by cargo commands, so a heavy dependent does not share a native job (orthic#88, G16)", () => {
  const config = JSON.parse(fs.readFileSync(path.join(ROOT, "ci/gate.config.json"), "utf8"));
  const check = ["rightkit-agent-engine", "rightkit-agent-engine-mobile-runtime", "rightkit-agent-server"];
  for (const [host, label, closure] of [["windows", "windows-2025", 4], ["macos", "xcode-27", 2]]) {
    const plan = planHost({ host, label, universe: { rust: [], npm: [] }, selection: { rust: { test: [], check } }, config, maxJobs: { closure } });
    assert.equal(plan.closure.length, 2, `${host}: three dependents with eight check commands are two jobs, not one`);
    assert.deepEqual(plan.closure.flatMap((job) => job.tokens.split(" ")).sort(), check.map((name) => `rust-check:${name}`).sort(), `${host}: every dependent exactly once`);
    assert.ok(plan.closure.some((job) => job.tokens === "rust-check:rightkit-agent-server"), `${host}: the dependent with the most feature rows has a job of its own`);
  }
  const one = planHost({ host: "macos", label: "xcode-27", universe: { rust: [], npm: [] }, selection: { rust: { test: [], check: ["rightkit-agent-engine"] } }, config, maxJobs: { closure: 2 } });
  assert.equal(one.closure.length, 1);
});

test("closure cache keys follow sorted members and their check rows, independent of the job number", () => {
  const key = (check, rust = {}) => planHost({
    host: "macos", label: "xcode-27", universe: { rust: [], npm: [] }, selection: { rust: { test: [], check } },
    config: { rust }, maxJobs: { closure: 1 },
  }).closure[0].cacheKey;
  assert.equal(key(["a", "b"]), key(["b", "a"]));
  assert.notEqual(key(["a"]), key(["b"]));
  assert.notEqual(key(["a"]), key(["a"], { a: { checkFeatureSets: [["--features", "extra"]] } }));
});

test("#2337 fits both native matrices with each Rust command exactly once", () => {
  const config = JSON.parse(fs.readFileSync(path.join(ROOT, "ci/gate.config.json"), "utf8"));
  const crates = crateWorkspaces(ROOT);
  const deps = pathDependencies(ROOT, {}, crates);
  const rust = ["agent-coding-tools", "agent-engine-core", "agent-engine-mobile-runtime", "agent-engine-protocol",
    "agent-orchestration", "agent-server", "dictation-text-pipeline", "hooks", "llm", "mcp", "shorts", "terminal-ui"].map((n) => `rightkit-${n}`);
  const npm = ["agent-ui-approvals", "agent-ui-components", "agent-ui-core", "agent-ui-hooks", "agent-ui-settings",
    "agent-ui-workbench", "build-control-policy", "document-workspace", "legal", "mail-ui", "release", "terminal-ui", "video-ui"].map((n) => `packages/${n}`);
  const universe = { rust: crates.map((c) => c.name), npm };
  const selection = { rust: { test: rust, check: [...reverseDependents(rust, deps)] }, npm: { test: npm } };
  for (const [host, label, platform, arch] of [["macos", "xcode-27", "darwin", "arm64"], ["windows", "windows-2025", "win32", "x64"]]) {
    const maxJobs = matrixMaxParallel(CI, host);
    const plan = (limits) => planHost({ host, label, config, universe, selection, maxJobs: limits });
    const raw = plan({ closure: maxJobs.closure });
    const fit = plan(maxJobs);
    if (host === "macos") {
      const expensive = ["agent-server", "agent-engine-mobile-runtime", "agent-coding-tools", "agent-engine-core"];
      const jobs = expensive.map((n) => fit.shards.find((j) => j.tokens.split(" ").includes((n === "agent-server" ? "rust-static:rightkit-" : "rust:rightkit-") + n)));
      assert.equal(new Set(jobs).size, 4);
      assert.ok(!jobs[0].tokens.includes("rust:rightkit-agent-orchestration"));
    }
    assert.throws(() => assertGateStartFits({ workflow: CI, key: host, plan: raw }), /max-parallel/);
    assertGateStartFits({ workflow: CI, key: host, plan: fit });
    assert.deepEqual(fit.closure, raw.closure);
    const expected = tokensOf(raw.shards).flatMap((token) => token === "rust:rightkit-agent-server"
      ? ["rust-static:rightkit-agent-server", "rust-runtime:rightkit-agent-server"] : [token]);
    assert.deepEqual(tokensOf(fit.shards), expected.sort());
    const commands = (jobs) => jobs.filter((j) => j.rust).flatMap((j) =>
      requiredShardCommands(j.tokens, { config, nativePublication: { platform, arch } }).map((c) => JSON.stringify(c))).sort();
    assert.deepEqual(commands(fit.shards), commands(raw.shards));
    for (const j of fit.shards.filter((j) => j.rust && !raw.shards.some((original) => original.tokens === j.tokens))) {
      assert.ok(!raw.shards.some((original) => original.cacheKey === j.cacheKey));
    }
    assert.deepEqual(plan(maxJobs), fit);
  }
});

test("combined Rust jobs isolate cache entries and never duplicate work in closure", () => {
  const names = ["a", "b", "c", "d", "e", "f"];
  const plan = (test, rust = {}, check = []) => planHost({
    host: "macos", label: "xcode-27", universe: { rust: names }, selection: { rust: { test, check } },
    config: { rust }, maxJobs: { shards: 1 },
  }).shards;
  const [job] = plan(names);
  assert.equal(job.units, names.length);
  assert.deepEqual(plan([...names].reverse()), [job]);
  assert.notEqual(plan(names.slice(1))[0].cacheKey, job.cacheKey);
  assert.notEqual(plan(names, { a: { alsoSerial: true } })[0].cacheKey, job.cacheKey);
  assert.throws(() => plan(names, {}, ["a"]), /tested crate cannot also run in closure/);
  const heavy = { a: { featureSets: [["--all-features"]], consumerRows: Array(10).fill({}) } };
  const tooMany = plan(names, heavy);
  assert.ok(tooMany.length > 1 && tooMany.some((j) => j.tokens === "rust:a"));
});

test("planHost cuts npm jobs to the matrix's max-parallel, covers every unit once, and respects solo jobs", () => {
  const dirs = manyNpm(40);
  const selection = { rust: { test: [], check: [] }, npm: { test: dirs }, root: ["suite"], swift: [] };
  const uncapped = planHost({ host: "macos", label: "xcode-27", universe: { rust: [], npm: dirs }, selection });
  assert.ok(uncapped.shards.length > 5, "the fixture must plan more jobs than one wave, or it shows nothing");
  for (const cap of [5, 3, 12]) {
    const capped = planHost({ host: "macos", label: "xcode-27", universe: { rust: [], npm: dirs }, selection, maxJobs: { shards: cap, closure: 2 } });
    assert.ok(capped.shards.length <= Math.min(cap, uncapped.shards.length), `cap ${cap}: ${capped.shards.length} jobs`);
    assert.deepEqual(tokensOf(capped.shards), tokensOf(uncapped.shards), `cap ${cap}: units changed`);
    assert.equal(new Set(capped.shards.map((job) => job.id)).size, capped.shards.length);
    assert.equal(capped.shards.filter((job) => job.kind === "root").length, 1, "the root job is not merged into npm");
    assert.equal(capped.shards.reduce((n, job) => n + job.units, 0), uncapped.shards.reduce((n, job) => n + job.units, 0));
  }
  // The merge stops at the cap: a cap of 5 leaves exactly five jobs when more were planned.
  assert.equal(planHost({ host: "macos", label: "xcode-27", universe: { rust: [], npm: dirs }, selection, maxJobs: { shards: 5 } }).shards.length, 5);
  // Pinned solo jobs cannot merge even when that leaves the plan over the cap.
  const crates = Array.from({ length: 8 }, (_, i) => `crate-${i}`);
  const rust = planHost({ host: "macos", label: "xcode-27", universe: { rust: crates, npm: [] }, selection: { rust: { test: crates, check: [] }, npm: { test: [] }, root: [], swift: [] }, shards: { solo: crates }, maxJobs: { shards: 5, closure: 2 } });
  assert.equal(rust.shards.length, 8);
  assert.match(gateStartWaveProblem({ job: "shards-macos", planned: rust.shards.length, maxParallel: 5 }), /shards-macos is planned with 8 jobs but max-parallel is 5/);
});

test("planHost deals closure jobs into at most the closure matrix's max-parallel, and every npm package of this repository fits ci.yml's macOS matrix", () => {
  const dependents = Array.from({ length: 45 }, (_, i) => `dep-${String(i).padStart(2, "0")}`);
  const selection = { rust: { test: [], check: dependents }, npm: { test: [] }, root: [], swift: [] };
  const free = planHost({ host: "macos", label: "xcode-27", universe: { rust: dependents, npm: [] }, selection });
  assert.equal(free.closure.length, 4, "closureMaxJobs alone would plan four");
  const limits = matrixMaxParallel(CI, "macos");
  const fit = planHost({ host: "macos", label: "xcode-27", universe: { rust: dependents, npm: [] }, selection, maxJobs: limits });
  assert.equal(fit.closure.length, limits.closure);
  assert.deepEqual(tokensOf(fit.closure), tokensOf(free.closure));
  // The npm packages of this repository, planned as ci.yml's macOS matrix would be for a commit that touches every one of them.
  const npm = fs.readdirSync(path.join(ROOT, "packages")).filter((d) => fs.existsSync(path.join(ROOT, "packages", d, "package.json"))).map((d) => `packages/${d}`);
  const all = planHost({ host: "macos", label: "xcode-27", universe: { rust: [], npm }, selection: { rust: { test: [], check: [] }, npm: { test: npm }, root: [], swift: [] }, maxJobs: limits });
  assert.ok(all.shards.length <= limits.shards, `${all.shards.length} npm jobs, max-parallel ${limits.shards}`);
});

test("fitNpmJobsToWave merges the two smallest npm jobs first and stops at the cap or at the last npm job", () => {
  const job = (id, kind, units) => ({ id, kind, tokens: Array.from({ length: units }, (_, i) => `${kind}:${id}-${i}`).join(" "), units });
  const jobs = [job("npm-a", "npm", 6), job("npm-b", "npm", 1), job("rust-x", "rust", 2), job("npm-c", "npm", 2)];
  fitNpmJobsToWave(jobs, 3);
  assert.deepEqual(jobs.map((j) => [j.id, j.units]).sort(), [["npm-a", 6], ["npm-b", 3], ["rust-x", 2]]);
  assert.equal(jobs.find((j) => j.id === "npm-b").tokens.split(" ").length, 3);
  const none = [job("rust-a", "rust", 1), job("rust-b", "rust", 1)];
  assert.equal(fitNpmJobsToWave(none, 1).length, 2, "rust jobs are never merged");
  assert.equal(fitNpmJobsToWave([job("npm-a", "npm", 1), job("npm-b", "npm", 1)], undefined).length, 2, "no cap, no merge");
});

const plan = (env, ...args) => spawnSync(process.execPath, [path.join(ROOT, "scripts/ci/ci-plan.mjs"), ...args], {
  cwd: ROOT, encoding: "utf8",
  env: { PATH: process.env.PATH, HOME: process.env.HOME, GITHUB_EVENT_NAME: "workflow_dispatch", GITHUB_REPOSITORY: "bogusyogi/rightkit", ...env },
});
const git = (...args) => spawnSync("git", args, { cwd: ROOT, encoding: "utf8" }).stdout.trim();

test("ci-plan: a gate start on another tree, commit or repository stops before anything is planned; its admission needs no proof", () => {
  const head = git("rev-parse", "HEAD");
  const headTree = git("rev-parse", "HEAD^{tree}");
  const good = { GITHUB_SHA: head, RK_EXPECTED_SHA: head, RK_EXPECTED_TREE: headTree };
  const admitted = plan(good, "--verify-admission");
  assert.equal(admitted.status, 0, admitted.stderr);
  for (const [why, env, message] of [
    ["push", { ...good, GITHUB_EVENT_NAME: "push" }, /CI admission requires a workflow dispatch/],
    ["pull request", { ...good, GITHUB_EVENT_NAME: "pull_request" }, /CI admission requires a workflow dispatch/],
    ["another tree", { ...good, RK_EXPECTED_TREE: tree }, /gate start refused: the commit's tree is/],
    ["another commit", { ...good, RK_EXPECTED_SHA: sha }, /gate start refused: the run was started on/],
    ["a run on another commit", { ...good, GITHUB_SHA: sha }, /gate start refused: the run was started on/],
    ["another repository", { ...good, GITHUB_REPOSITORY: "someone/fork" }, /a gate start is for bogusyogi\/rightkit only/],
  ]) {
    for (const args of [[], ["--verify-admission"]]) {
      const refused = plan(env, ...args);
      assert.equal(refused.status, 1, `${why} ${args.join(" ")}`);
      assert.match(refused.stderr, message, why);
      assert.equal(refused.stdout, "", `${why}: nothing is planned`);
    }
  }
  // The fixture route is retired (it verified signed broker receipts): a selector is refused by name, with or without a compile proof, and never planned.
  for (const env of [{ ...good, RK_UNITS: "rust:rightkit-decimal" }, { ...good, RK_UNITS: "rust:rightkit-decimal", RK_COMPILE_PROOF: "{}" }]) {
    for (const args of [["--verify-admission"], []]) {
      const fixture = plan(env, ...args);
      assert.equal(fixture.status, 1, args.join(" "));
      assert.match(fixture.stderr, /the signed compile-proof fixture route is retired/, args.join(" "));
      assert.equal(fixture.stdout, "", "nothing is planned");
    }
  }
});

// --- the workflow itself -------------------------------------------------------------------------------------------

test("ci.yml is startable by the gate: the trigger and the three inputs, in the form the gate's own check reads", () => {
  // rustright qualification-gate/src/dispatch.go, ciStartable.
  assert.match(CI_TEXT, /^\s*workflow_dispatch\s*:/m);
  for (const input of ["expected_sha", "expected_tree", "request_id"]) assert.match(CI_TEXT, new RegExp(`^\\s+${input}\\s*:`, "m"), input);
  // The gate sends those three and nothing else, so no other input may be required.
  const inputs = CI.on.workflow_dispatch.inputs;
  const required = Object.entries(inputs).filter(([, spec]) => String(spec.required) === "true").map(([name]) => name).sort();
  assert.deepEqual(required.filter((name) => !["expected_sha", "expected_tree", "request_id"].includes(name)), []);
  assert.deepEqual(required, ["expected_sha", "request_id"], "expected_tree stays optional in the form, though the gate always sends it");
  assert.equal(inputs.compile_proof, undefined, "no signed compile proof input: the fixture route is retired");
  assert.equal(inputs.expected_tree.type, "string");
  assert.equal(CI["run-name"], "rightkit-shared-ci ${{ inputs.request_id || github.event_name }}", "the door finds the run by the request id in its name");
});

test("GC-T25: only dispatch starts ci.yml, and a started run is never cancelled", () => {
  assert.deepEqual(Object.keys(CI.on), ["workflow_dispatch"]);
  assert.ok(!CI.jobs.plan.steps.some((step) => /last-green\.mjs resolve/.test(step.run ?? "")), "a dispatch never uses a push baseline");
  assert.ok(!CI.jobs.summary.steps.some((step) => step.name === "Static validation verdict"));
  for (const key of ["pull_request", "pull_request_target", "schedule"]) assert.ok(!(key in CI.on), `no ${key} trigger key`);
  assert.ok(!/^\s{0,4}(push|pull_request|pull_request_target|schedule)\s*:/m.test(CI_TEXT.slice(0, CI_TEXT.indexOf("\njobs:"))), "no trigger-shaped key before the jobs");
  assert.equal(String(CI.concurrency["cancel-in-progress"]), "false");
  const conditions = [];
  const collect = (node) => { if (node && typeof node === "object") for (const [k, v] of Object.entries(node)) { if (k === "if") conditions.push(String(v)); collect(v); } };
  collect(CI.jobs);
  assert.ok(conditions.length > 0 && conditions.every((c) => !/pull_request/.test(c)), "no step or job condition mentions pull_request");
});

test("ci.yml: the guard checks expected_tree, and plan stops on another commit or tree before preflight", () => {
  const guard = CI.jobs["private-repo-guard"].steps[0];
  assert.equal(guard.env.RK_EXPECTED_TREE, "${{ inputs.expected_tree }}");
  assert.ok(guard.run.includes('[[ -z "$RK_EXPECTED_TREE" || "$RK_EXPECTED_TREE" =~ ^[0-9a-f]{40}$ ]]'));
  assert.ok(!/\$\{\{/.test(guard.run), "inputs reach the script through env only");
  const steps = CI.jobs.plan.steps;
  const at = steps.findIndex((step) => /commit and tree the gate passed/.test(step.name ?? ""));
  assert.equal(at, 1, "right after the checkout");
  assert.equal(steps[at].if, "${{ github.event_name == 'workflow_dispatch' && inputs.expected_tree != '' }}");
  assert.ok(steps[at].run.includes('test "$(git rev-parse HEAD)" = "$RK_EXPECTED_SHA"'));
  assert.ok(steps[at].run.includes(`test "$(git rev-parse 'HEAD^{tree}')" = "$RK_EXPECTED_TREE"`));
  assert.ok(!/\$\{\{/.test(steps[at].run));
  const preflight = steps.findIndex((step) => /preflight\.mjs/.test(step.run ?? ""));
  assert.ok(at < preflight);
  assert.ok(steps[preflight].run.includes('RK_PUSH_BEFORE="$(git rev-parse HEAD^)"'));
  const planStep = steps.find((step) => step.id === "plan");
  assert.equal(planStep.env.RK_EXPECTED_TREE, "${{ inputs.expected_tree }}");
  assert.equal(planStep.env.RK_EXPECTED_SHA, "${{ inputs.expected_sha }}");
  assert.equal(CI.jobs.plan.outputs.gate_start, "${{ steps.plan.outputs.gate_start }}");
});

test("ci.yml: a gate start runs Cargo.lock and rustfmt and the secret scan, and no hosted job runs Class A (item 138 (5); G17)", () => {
  const steps = CI.jobs.hygiene.steps;
  const admission = steps.find((step) => step.id === "ci_admission");
  assert.equal(admission.if, "${{ github.event_name == 'workflow_dispatch' }}");
  assert.equal(admission.run, "node scripts/ci/ci-plan.mjs --verify-admission");
  assert.equal(admission.env.RK_EXPECTED_TREE, "${{ inputs.expected_tree }}");
  assert.equal(admission.env.RK_EXPECTED_SHA, "${{ inputs.expected_sha }}");
  const gated = steps.filter((step) => /--steps lock,fmt|secret-scan\.mjs/.test(step.run ?? ""));
  assert.equal(gated.length, 2);
  for (const step of gated) {
    assert.ok(step.if.includes("steps.ci_admission.outcome == 'success'") && !step.if.includes("github.event_name !="), step.name);
    assert.ok(!/gate_start|expected_tree/.test(step.if), `${step.name}: no way around it for a gate start`);
    assert.ok(steps.indexOf(step) > steps.indexOf(admission));
  }
  // Class A runs in the gate's own local run before dispatch, never in a hosted job.
  for (const [name, job] of Object.entries(CI.jobs)) {
    for (const step of job.steps ?? []) {
      assert.ok(!/rightkit-gate/.test(step.run ?? ""), `${name}: ${step.name ?? step.run} must not run the gate's check door`);
      assert.ok(!/rk-gate-class-a-|gate-home\/|\.rustright-gate/.test(`${step.run ?? ""}${JSON.stringify(step.with ?? {})}`), `${name}: ${step.name ?? step.run} must not stage the gate or its Class A cache`);
    }
  }
  for (const job of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) assert.ok(CI.jobs[job].needs.includes("hygiene"), `${job} waits for hygiene`);
});

/** A job's limit on a gate start: a number, or the first arm of `gate_start == 'true' && N || M`. */
function gateStartLimit(job) {
  const value = CI.jobs[job]["timeout-minutes"];
  if (/^\d+$/.test(String(value))) return Number(value);
  const m = /^\$\{\{ needs\.plan\.outputs\.gate_start == 'true' && (\d+) \|\| (\d+) \}\}$/.exec(String(value));
  assert.ok(m, `${job}: timeout-minutes ${JSON.stringify(value)} is neither a number nor the gate-start form`);
  assert.ok(CI.jobs[job].needs.includes("plan"), `${job} reads plan's output, so it needs plan`);
  return Number(m[1]);
}

test("G16: each native job has room for the observed 312 s setup and cleanup within the same critical path (#2366)", () => {
  const overheadMinutes = Math.ceil(312 / 60);
  for (const job of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) {
    const step = job.startsWith("closure") ? "Dependent closure check" : "Gate shard";
    // Run 49170576121 passed seven static commands and hit minute 20 during the eighth.
    // The final test must be able to use whatever remains of the same 40 minutes.
    const gates = CI.jobs[job].steps.filter((s) => s.run?.includes("scripts/ci/gate.mjs"));
    assert.equal(gates.length, 1, job);
    assert.equal(gates[0].name, step);
    assert.equal(gates[0]["timeout-minutes"], job.startsWith("closure") ? "40" : "${{ matrix.rust && 40 || 20 }}", job);
    assert.equal(gateStartLimit(job), 40 + overheadMinutes, job);
  }
  assert.equal(gateStartLimit("hygiene"), 10 - overheadMinutes);
});

test("G16: a gate start's critical path ends inside 60 minutes of job limits (item 138 (2))", () => {
  const limit = Object.fromEntries(["private-repo-guard", "plan", "hygiene", "shards-windows", "shards-macos", "closure-windows", "closure-macos", "ownership", "publish-route", "summary"].map((job) => [job, gateStartLimit(job)]));
  const native = Math.max(limit["shards-windows"], limit["shards-macos"], limit["closure-windows"], limit["closure-macos"]);
  // guard -> plan -> hygiene -> shards and closure (in parallel) -> summary; ownership and publish-route run beside them from plan.
  assert.equal(CI.jobs["private-repo-guard"].needs, undefined, "the guard is the first job");
  assert.deepEqual(CI.jobs.plan.needs, ["private-repo-guard"]);
  for (const job of ["shards-windows", "shards-macos", "closure-windows", "closure-macos"]) assert.deepEqual([...CI.jobs[job].needs].sort(), ["hygiene", "plan"]);
  for (const job of ["hygiene", "ownership", "publish-route"]) assert.deepEqual(CI.jobs[job].needs, ["plan"]);
  const beside = Math.max(limit.hygiene + native, limit.ownership, limit["publish-route"]);
  const total = limit["private-repo-guard"] + limit.plan + beside + limit.summary;
  assert.deepEqual({ guard: limit["private-repo-guard"], plan: limit.plan, hygiene: limit.hygiene, native, summary: limit.summary, total }, { guard: 1, plan: 4, hygiene: 4, native: 46, summary: 5, total: 60 });
  assert.ok(total <= 60, `the limits along a gate start's critical path add up to ${total} minutes`);
  // The marker jobs do not run on a gate start: it proves no baseline.
  for (const job of ["mark-green-windows", "mark-green-macos"]) assert.ok(CI.jobs[job].if.includes("needs.plan.outputs.proves_baseline == 'true'"));
});

test("G16: every job of ci.yml carries a limit of its own; none is left to GitHub's 360 minutes", () => {
  const without = Object.entries(CI.jobs).filter(([, job]) => job["timeout-minutes"] === undefined).map(([name]) => name);
  assert.deepEqual(without, []);
  for (const [name, job] of Object.entries(CI.jobs)) {
    const value = String(job["timeout-minutes"]);
    const numbers = /^\d+$/.test(value) ? [Number(value)] : (/^\$\{\{ needs\.plan\.outputs\.gate_start == 'true' && (\d+) \|\| (\d+) \}\}$/.exec(value) ?? []).slice(1).map(Number);
    assert.ok(numbers.length > 0 && numbers.every((n) => n >= 1 && n <= 60), `${name}: ${value}`);
  }
});

test("the summary job checks out every file its verdict imports (run 48827660232 ended in ERR_MODULE_NOT_FOUND)", () => {
  const checkout = CI.jobs.summary.steps.find((step) => /^actions\/checkout@/.test(step.uses ?? ""));
  const held = String(checkout.with["sparse-checkout"]).split("\n").map((line) => line.trim()).filter(Boolean);
  assert.equal(String(checkout.with["sparse-checkout-cone-mode"]), "true");
  const verdict = CI.jobs.summary.steps.find((step) => step.id === "verdict");
  const entry = /^node (\S+\.mjs)$/.exec(verdict.run)[1];
  const seen = new Set();
  const walk = (file) => {
    if (seen.has(file)) return;
    seen.add(file);
    for (const m of fs.readFileSync(file, "utf8").matchAll(/^\s*(?:import|export)\s[^;]*?from\s+["']([^"']+)["']|^\s*import\s+["']([^"']+)["']/gm)) {
      const spec = m[1] ?? m[2];
      if (spec.startsWith("node:")) continue;
      assert.ok(spec.startsWith("."), `${path.relative(ROOT, file)} imports the package ${spec}, and the summary job installs none`);
      walk(path.resolve(path.dirname(file), spec));
    }
  };
  walk(path.join(ROOT, entry));
  const outside = [...seen].map((file) => path.relative(ROOT, file).split(path.sep).join("/")).filter((file) => !held.some((dir) => file.startsWith(`${dir}/`)));
  assert.deepEqual(outside, []);
  assert.ok(seen.size > 3, "the walk followed shards.mjs into packages/release");
});

// A gate build names its commit in full, or through the one job-level name the pin contract binds: RUSTRIGHT, or
// PREVIOUS_ENGINE for the earlier engine (gate-preflight-contract.mjs checkPins refuses a step override, a shell
// rebinding, an unbound folder and a checkout of another revision; gate-preflight.test.mjs attacks each).
// Returns the commit the line embeds, read from the workflow and not from the shell.
function embeddedCommit(job, step, line, where) {
  const embed = /-ldflags "-X main\.commit=(?:([0-9a-f]{40})|\$(RUSTRIGHT|PREVIOUS_ENGINE))"/.exec(line);
  assert.ok(embed, `${where}: a gate build tells the gate its own commit: ${line.trim()}`);
  if (embed[1]) return embed[1];
  assert.equal(step.env?.[embed[2]], undefined, `${where}: the build step rebinds ${embed[2]}`);
  assert.match(String(job.env?.[embed[2]]), /^[0-9a-f]{40}$/, `${where}: ${embed[2]} is not one full commit for the whole job`);
  return job.env[embed[2]];
}
const gateBuilds = (job, where) => (job.steps ?? []).flatMap((step) => String(step.run ?? "").split("\n")
  .filter((line) => /\bgo build\b/.test(line) && /gate/.test(line))
  .map((line) => ({ step, line: line.trim(), commit: embeddedCommit(job, step, line, where), output: /-o "([^"]+)"/.exec(line)?.[1], source: line.trim().split(" ").at(-1) })));

test("both hosted door proofs check out the launcher's gate and pin its matching standard", () => {
  const workflow = parseYaml(fs.readFileSync(path.join(ROOT, ".github/workflows/r22-qualification-proof.yml"), "utf8"));
  assert.deepEqual(Object.keys(workflow.jobs).sort(), ["candidate-admission", "packaged-launcher", "qualified"]);
  for (const name of ["candidate-admission", "packaged-launcher"]) {
    const { steps, env } = workflow.jobs[name];
    assert.equal(env.RUSTRIGHT, GATE_COMMIT, name);
    const sources = steps.filter((step) => step.with?.repository === "bogusyogi/rustright" && step.with.path === "rustright");
    assert.equal(sources.length, 1);
    assert.equal(sources[0].with.ref, "${{ env.RUSTRIGHT }}", name);
    const checkout = steps.find((step) => step.with?.path === "rightkit");
    assert.ok(["0", "2"].includes(String(checkout.with["fetch-depth"])), "include the parent for repository preflight");
    assert.ok(steps.some(step => step.run?.includes("pnpm install") && step.run.includes("--frozen-lockfile") && step.run.includes("--ignore-scripts")));
    const build = steps.find((step) => step.run?.includes("go build"));
    assert.equal(build["working-directory"], "rustright/qualification-gate/src", name);
    assert.ok(build.run.includes('test "$(git rev-parse HEAD)" = "$RUSTRIGHT"'), name);
    const exe = name === "packaged-launcher" ? "$exe" : "";
    const standard = gateBuilds(workflow.jobs[name], name).filter((row) => row.output === `$RUNNER_TEMP/gate-bin/gate-standard${exe}`);
    assert.deepEqual(standard.map((row) => [row.step === build, row.commit, row.source]), [[true, GATE_COMMIT, "./standard"]], name);
  }
  // The admission job runs the gate it builds from the pinned commit, behind the floor the hosted app jobs use.
  const admission = workflow.jobs["candidate-admission"];
  assert.deepEqual(gateBuilds(admission, "candidate-admission").map((row) => [row.output, row.commit, row.source]), [
    ["$RUNNER_TEMP/gate-bin/gate", GATE_COMMIT, "."], ["$RUNNER_TEMP/gate-bin/gate-standard", GATE_COMMIT, "./standard"],
  ]);
  assert.ok(admission.steps.some(step => step.run?.includes("GATE_FLOOR_SCRIPT")));
  assert.deepEqual(admission.steps.filter((step) => step.with?.repository === "bogusyogi/rustright").map((step) => step.with.path), ["rustright"]);
  // The native job compiles no second gate from the pin. RustRight's own qualification builds the gate once from the
  // checked-out source, binds it to that source and stages those bytes under gate-bin; the packaged entry then runs
  // exactly them (rustright testkit/PACKAGED-ENTRY.md, qualify-gate-package.mjs consume). A gate built by a workflow
  // line here would be a second, unqualified program in the one folder the hosted door admits.
  const native = workflow.jobs["packaged-launcher"];
  const builds = gateBuilds(native, "packaged-launcher");
  assert.deepEqual(builds.map((row) => [row.output, row.commit, row.source]), [
    ["$RUNNER_TEMP/gate-bin/gate-standard$exe", GATE_COMMIT, "./standard"],
    ["$RUNNER_TEMP/previous-gate/gate$exe", native.env.PREVIOUS_ENGINE, "."],
  ]);
  const consume = native.steps.findIndex((step) => step.run?.includes("qualify-gate-package.mjs consume"));
  assert.ok(builds.every((row) => native.steps.indexOf(row.step) < consume), "both programs exist before the packaged entry runs");
  assert.ok(fs.readFileSync(path.join(ROOT, "scripts/ci/qualify-gate-package.mjs"), "utf8").includes('summary.artifacts.find((row) => row.name === "gate")'), "the packaged entry runs the gate RustRight's qualification staged");
  // The earlier engine is rebuilt from its own qualified commit, in its own folder, only for the upgrade journey.
  assert.match(native.env.PREVIOUS_ENGINE, /^[0-9a-f]{40}$/);
  assert.notEqual(native.env.PREVIOUS_ENGINE, GATE_COMMIT);
  const previous = native.steps.filter((step) => step.with?.repository === "bogusyogi/rustright" && step.with.path !== "rustright");
  assert.deepEqual(previous.map((step) => [step.with.path, step.with.ref, String(step.with["persist-credentials"])]), [["rustright-previous", "${{ env.PREVIOUS_ENGINE }}", "false"]]);
  assert.equal(builds[1].step["working-directory"], "rustright-previous/qualification-gate/src");
  assert.ok(builds[1].step.run.includes('test "$(git rev-parse HEAD)" = "$PREVIOUS_ENGINE"'));
  const final = workflow.jobs.qualified;
  assert.equal(final.if, "always()");
  assert.deepEqual(final.needs, ["candidate-admission", "packaged-launcher"]);
  assert.deepEqual(final.steps[0].env, { PRODUCER: "${{ needs.candidate-admission.result }}", NATIVE: "${{ needs.packaged-launcher.result }}" });
  assert.ok(final.steps[0].run.includes('test "$PRODUCER" = success'));
  assert.ok(final.steps[0].run.includes('test "$NATIVE" = success'));
  assert.ok(final.steps.some(step => step.run?.includes("qualify-gate-package.mjs join")));
});

test("candidate admission builds from the exact RustRight revision reported by the gate", () => {
  const workflow = parseYaml(fs.readFileSync(path.join(ROOT, ".github/workflows/r22-qualification-proof.yml"), "utf8"));
  const admission = workflow.jobs["candidate-admission"];
  const pin = admission.env.RUSTRIGHT;
  assert.match(pin, /^[a-f0-9]{40}$/);
  assert.equal(pin, GATE_COMMIT);
  const build = admission.steps.find((s) => s.run?.includes("go build"));
  assert.ok(build.run.includes('test "$(git rev-parse HEAD)" = "$RUSTRIGHT"'));
  const gate = gateBuilds(admission, "candidate-admission").filter((row) => row.output === "$RUNNER_TEMP/gate-bin/gate");
  assert.deepEqual(gate.map((row) => [row.step === build, row.commit, row.source]), [[true, pin, "."]]);
  const consumer = workflow.jobs["packaged-launcher"];
  assert.equal(consumer.env.RUSTRIGHT, pin);
  assert.equal(consumer.needs, "candidate-admission");
  assert.equal(consumer.env.EXPECTED_DIGEST, "${{ needs.candidate-admission.outputs.digest }}");
  assert.deepEqual(consumer.strategy.matrix.host, ["windows-2025", "macos-latest"]);
  assert.ok(admission.steps.some((s) => s.id === "package" && s.run.includes("qualify-gate-package.mjs produce")));
  assert.ok(consumer.steps.some((s) => s.run?.includes("qualify-gate-package.mjs consume")));
  const upload = admission.steps.find((s) => s.uses?.startsWith("actions/upload-artifact@"));
  const download = consumer.steps.find((s) => s.uses?.startsWith("actions/download-artifact@"));
  assert.equal(download.with.name, upload.with.name);
  assert.equal(download.with.path, upload.with.path);
});

test("GC-T25: no workflow starts on a push or pull request and every gate build carries main.commit", () => {
  const dir = path.join(ROOT, ".github/workflows");
  let builds = 0;
  for (const name of fs.readdirSync(dir).filter((f) => /\.ya?ml$/.test(f))) {
    const text = fs.readFileSync(path.join(dir, name), "utf8"), doc = parseYaml(text);
    const on = doc.on ?? {};
    const triggers = typeof on === "string" ? [on] : Array.isArray(on) ? on : Object.keys(on);
    for (const key of ["push", "pull_request", "pull_request_target"]) assert.ok(!triggers.includes(key), `${name}: no ${key} trigger`);
    if (name === "chrome-pins.yml") assert.deepEqual(triggers, ["workflow_dispatch"]);
    // Every gate build in the file's text is a line of some job's step, so each is read with the job that binds its commit.
    const seen = Object.entries(doc.jobs ?? {}).flatMap(([id, job]) => gateBuilds(job, `${name}/${id}`));
    for (const row of seen) assert.match(row.commit, /^[0-9a-f]{40}$/, `${name}: a gate build tells the gate its own commit: ${row.line}`);
    assert.deepEqual(seen.map((row) => row.line).sort(), text.split("\n").filter((line) => /\bgo build\b/.test(line) && /gate/.test(line)).map((line) => line.trim()).sort(), `${name}: a gate build outside a job's steps`);
    builds += seen.length;
  }
  assert.ok(builds >= 4, "the workflows build the gate, its standard twice and the earlier engine");
  // A build that names no commit, an unknown name, or a name the job does not bind to a full commit is refused.
  const job = { env: { RUSTRIGHT: "a".repeat(40), SHORT: "abc123" } };
  const refused = (run, env = job.env, stepEnv) => assert.throws(() => gateBuilds({ env, steps: [{ run, env: stepEnv }] }, "sample"), /gate build tells the gate its own commit|rebinds|not one full commit/, run);
  assert.equal(gateBuilds({ ...job, steps: [{ run: 'go build -ldflags "-X main.commit=$RUSTRIGHT" -o "gate" .' }] }, "sample")[0].commit, "a".repeat(40));
  refused('go build -o "gate" .');
  refused('go build -ldflags "-X main.commit=" -o "gate" .');
  refused('go build -ldflags "-X main.commit=abc123" -o "gate" .');
  refused('go build -ldflags "-X main.commit=$SHORT" -o "gate" .');
  refused('go build -ldflags "-X main.commit=$OTHER" -o "gate" .');
  refused('go build -ldflags "-X main.commit=${RUSTRIGHT:-x}" -o "gate" .');
  refused("go build -ldflags '-X main.commit=$RUSTRIGHT' -o \"gate\" .");
  refused('go build -ldflags "-X main.commit=$RUSTRIGHT" -o "gate" .', {});
  refused('go build -ldflags "-X main.commit=$RUSTRIGHT" -o "gate" .', { RUSTRIGHT: "abc" });
  refused('go build -ldflags "-X main.commit=$RUSTRIGHT" -o "gate" .', job.env, { RUSTRIGHT: "b".repeat(40) });
});

// The gate-start path of ci-plan: it plans the commit's diff, cuts the plan to max-parallel and refuses what still does not fit. ci-plan runs `gate.mjs --plan`
// against HEAD^..HEAD, so a run of the whole script depends on what the commit under test touches (a commit that changes scripts/ci is itself refused for
// "Rust global input(s) changed"); the refusal is therefore exercised through assertGateStartFits, the one function ci-plan calls, on real planHost output.
test("ci-plan's gate-start path: assertGateStartFits refuses a plan that is over one wave, names the job, and passes the plan the planner cuts", () => {
  const planned = (n, kind = "npm") => Array.from({ length: n }, (_, i) => ({ id: `${kind}-${i}`, kind, tokens: `${kind}:${i}`, units: 1 }));
  const fits = (key, shards, closure) => assertGateStartFits({ workflow: CI, key, plan: { shards: planned(shards), closure: planned(closure, "closure") } });
  assert.doesNotThrow(() => fits("macos", 6, 3));
  assert.doesNotThrow(() => fits("windows", 12, 4));
  assert.doesNotThrow(() => fits("macos", 0, 0));
  assert.throws(() => fits("macos", 7, 0), /^Error: shards-macos is planned with 7 jobs but max-parallel is 6/);
  assert.throws(() => fits("macos", 5, 4), /^Error: closure-macos is planned with 4 jobs but max-parallel is 3/);
  assert.throws(() => fits("windows", 14, 0), /^Error: shards-windows is planned with 14 jobs but max-parallel is 13/);
  // A matrix with no max-parallel cannot be held to one wave, even with nothing planned.
  const none = structuredClone(CI); delete none.jobs["shards-macos"].strategy["max-parallel"];
  assert.throws(() => assertGateStartFits({ workflow: none, key: "macos", plan: { shards: [], closure: [] } }), /shards-macos has no integer max-parallel to hold a gate start to \(G16\)/);
  // The plan the planner cuts for a commit that touches every npm package of this repository passes it, as the plan job runs it.
  const npm = fs.readdirSync(path.join(ROOT, "packages")).filter((d) => fs.existsSync(path.join(ROOT, "packages", d, "package.json"))).map((d) => `packages/${d}`);
  const selection = { rust: { test: [], check: [] }, npm: { test: npm }, root: [], swift: [] };
  const cut = planHost({ host: "macos", label: "xcode-27", universe: { rust: [], npm }, selection, maxJobs: matrixMaxParallel(CI, "macos") });
  assert.doesNotThrow(() => assertGateStartFits({ workflow: CI, key: "macos", plan: cut }));
  const uncut = planHost({ host: "macos", label: "xcode-27", universe: { rust: [], npm }, selection });
  if (uncut.shards.length > 6) assert.throws(() => assertGateStartFits({ workflow: CI, key: "macos", plan: uncut }), /shards-macos is planned with \d+ jobs but max-parallel is 6/);
  // ci-plan calls it for a gate start, once per runner, after planning with the matrices' limits, and nowhere else wraps it.
  const source = fs.readFileSync(path.join(ROOT, "scripts/ci/ci-plan.mjs"), "utf8");
  assert.match(source, /planHost\(\{[^}]*maxJobs: limits \}\);\s*\/\/[^\n]*\n\s*if \(gateStart\) assertGateStartFits\(\{ workflow, key: runner\.key, plan \}\);/);
});

test("#2341 isolates the measured Mac server checks without evicting the successful group", () => {
  const config = JSON.parse(fs.readFileSync(path.join(ROOT, "ci/gate.config.json"), "utf8"));
  const check = ["agent-server", "code-audit-commands", "context-client", "context-federation",
    "context-runtime", "evidence-commands", "memory", "memory-store", "agent-engine-mobile-runtime",
    "agent-orchestration", "context", "context-core", "context-provider-sdk", "evidence-application",
    "github", "memory-client", "repo-graph"].map((n) => "rightkit-" + n);
  const plan = (closure) => planHost({ host: "macos", label: "xcode-27", universe: { rust: check },
    selection: { rust: { test: [], check } }, config, maxJobs: { closure } });
  const old = plan(2);
  const current = plan(matrixMaxParallel(CI, "macos").closure);
  assert.equal(current.closure.length, 3);
  assert.deepEqual(current.closure[1], old.closure[1]);
  assert.equal(current.closure[2].tokens, "rust-check:rightkit-agent-server");
  assert.deepEqual(tokensOf(current.closure), check.map((name) => "rust-check:" + name).sort());
  assertGateStartFits({ workflow: CI, key: "macos", plan: current });
});
