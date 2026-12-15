// GATE-CONTRACT GC-T25: no push, pull request or schedule starts CI. Every lane renders only the gate's dispatch
// (`gh workflow run <wf> --ref <ref> -f request_id=... -f expected_sha=... -f expected_tree=...`), every checkout of the
// repository takes inputs.expected_sha, and the check job stops on a tree the gate did not pass before anything else runs.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { checkJob, GATE_DISPATCH_LANES, GATE_FLOOR_SCRIPT, GATE_ON_RUNNER_STEP_NAME, RUSTRIGHT_GATE, validateManifest } from "./manifest.mjs";
import { renderLanes } from "./sync.mjs";
import { decideSupersede } from "./supersede.mjs";
import { runNameCarries } from "../release/gate/go-door.mjs";
import { GATE_COMMIT } from "../release/gate/gate-pin.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const GATE_INPUTS = ["request_id", "expected_sha", "expected_tree"];
const FORBIDDEN_TRIGGERS = ["push", "pull_request", "pull_request_target", "schedule"];
const SWIFT_CHECK = { runner: "macos-15", xcodeVersion: "26.0", projectDirectory: "app", spec: "project.yml", project: "App.xcodeproj", scheme: "App", xcodegenVersion: "2.44.1" };
const NODE_BASE = {
  schemaVersion: 1,
  compile: "github-actions-only",
  matrix: { os: ["macos-15", "windows-2025"], node: ["24"] },
  packageManager: "pnpm@12.29.0",
  templateVersion: "1.0.0",
};
const HYBRID_BASE = {
  ...NODE_BASE,
  profile: "rust-hybrid",
  gate: { path: "tools/gate" },
  candidate: { os: ["macos-15"], buildScript: "b", checkScript: "c", artifactRoot: "t", admissionScript: "a", stageSummaryScript: "s" },
};
const NODE_LANES = ["ci", "qualification", "package-smoke", "release-candidate", "swift-check", "publish-npm", "publish-package-managers", "regenerate"];
const MANIFESTS = {
  node: { ...NODE_BASE, lanes: NODE_LANES, publish: { npm: { oidc: true, provenance: true }, homebrew: { tap: "owner/homebrew-tap", formulaName: "widget" }, winget: { packageIdentifier: "Owner.Widget" } }, regenerate: { script: "regen" }, swift: { check: SWIFT_CHECK } },
  nodeQueue: { ...NODE_BASE, lanes: ["ci", "qualification", "package-smoke", "release-candidate", "swift-check"], swift: { check: SWIFT_CHECK }, concurrency: { mainPushes: "queue", reason: "recorded exception" } },
  nodeTrunk: { ...NODE_BASE, lanes: ["ci", "qualification", "package-smoke", "release-candidate"], defaultBranch: "trunk" },
  hybrid: { ...HYBRID_BASE, lanes: ["ci", "release-candidate", "regenerate", "sign-existing"], regenerate: { script: "regen" }, signExisting: { macSignManifest: "build/sign-manifest.json", macPayloadMetadata: "payload.json" } },
  hybridIncremental: { ...HYBRID_BASE, lanes: ["ci"], ciIncremental: true, rustCache: { workspaces: ["engine", "."] } },
  hybridQueue: { ...HYBRID_BASE, lanes: ["ci"], concurrency: { mainPushes: "queue", reason: "recorded exception" } },
  hybridTrunk: { ...HYBRID_BASE, lanes: ["ci", "release-candidate"], defaultBranch: "trunk" },
};
const WORKFLOWS = {
  custom: { kind: "custom", on: { push: { branches: ["main"], paths: ["render/**"] }, pull_request: true, workflow_dispatch: true }, runsOn: "ubuntu-24.04", steps: [{ name: "Build", shell: "bash", run: "echo build" }], artifact: { name: "out-{sha}", path: "dist/**" } },
  "custom-push-only": { kind: "custom", on: { push: true }, runsOn: ["ubuntu-24.04", "macos-15"], steps: [{ name: "Build", shell: "bash", run: "echo build" }], artifact: { name: "out-{os}", path: "dist/**" } },
  "swift-host": { kind: "swift-host", on: { pull_request: true }, os: ["macos-15"], packages: ["packages/a"] },
  matrix: { kind: "dispatch-matrix", on: { push: true, workflow_dispatch: true }, inputs: { target: { description: "Target", required: true } }, plan: { shell: "bash", run: "echo 'matrix=[]' >> \"$GITHUB_OUTPUT\"" }, jobs: [{ id: "item", runsOn: "ubuntu-24.04", steps: [{ name: "Item", shell: "bash", run: "echo item" }] }] },
};

function renderAll(manifest) {
  const result = validateManifest(manifest);
  assert.deepEqual(result.errors, [], JSON.stringify(result.errors));
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-gate-dispatch-"));
  try {
    writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.52" } }));
    return renderLanes(manifest, dir);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const allRendered = () => {
  const files = [];
  for (const [name, manifest] of Object.entries(MANIFESTS)) {
    for (const file of renderAll(manifest)) files.push({ ...file, manifest, label: `${name}/${file.filename}` });
  }
  const withWorkflows = { ...NODE_BASE, lanes: ["ci"], workflows: WORKFLOWS };
  for (const file of renderAll(withWorkflows)) files.push({ ...file, manifest: withWorkflows, label: `workflows/${file.filename}` });
  return files;
};

/** The second-level keys of the top-level `on:` block. */
function onKeys(content) {
  const lines = content.split("\n");
  const start = lines.indexOf("on:");
  assert.ok(start >= 0, "the workflow has an `on:` block");
  const keys = [];
  for (let i = start + 1; i < lines.length && (lines[i] === "" || /^\s/.test(lines[i])); i += 1) {
    const match = /^ {2}([A-Za-z_]+):/.exec(lines[i]);
    if (match) keys.push(match[1]);
  }
  return keys;
}

/** The input names under `workflow_dispatch.inputs`. */
function dispatchInputs(content) {
  const lines = content.split("\n");
  const start = lines.indexOf("    inputs:");
  assert.ok(start >= 0, "workflow_dispatch declares inputs");
  const names = [];
  for (let i = start + 1; i < lines.length && (lines[i] === "" || /^ {6}/.test(lines[i])); i += 1) {
    const match = /^ {6}([a-z_]+):$/.exec(lines[i]);
    if (match) names.push(match[1]);
  }
  return names;
}

function inputBlock(content, name) {
  const at = content.indexOf(`\n      ${name}:\n`);
  assert.ok(at >= 0, `input ${name} is declared`);
  const next = content.slice(at + 1).search(/\n {6}[a-z_]+:\n|\n[a-z-]+:/);
  return `${content.slice(at, next < 0 ? undefined : at + 1 + next)}\n`;
}

function section(content, header) {
  const start = content.indexOf(`\n  ${header}:\n`);
  assert.ok(start >= 0, `job ${header} exists`);
  const rest = content.slice(start + 1);
  const next = rest.slice(1).search(/\n {2}[A-Za-z][A-Za-z0-9-]*:\n/);
  return next < 0 ? rest : rest.slice(0, next + 1);
}

test("no template carries a push, pull_request or schedule trigger key", () => {
  const dirs = [path.join(here, "templates"), path.join(here, "templates", "profiles", "rust-hybrid")];
  let seen = 0;
  for (const dir of dirs) {
    for (const name of readdirSync(dir).filter((file) => file.endsWith(".yml"))) {
      seen += 1;
      const text = readFileSync(path.join(dir, name), "utf8");
      for (const key of FORBIDDEN_TRIGGERS) {
        assert.ok(!new RegExp(`^ {0,4}${key}:`, "m").test(text), `${path.relative(here, path.join(dir, name))} has no ${key}: key`);
      }
    }
  }
  assert.ok(seen >= 12, `scanned every template (${seen})`);
});

test("no rendered workflow of any lane, profile or workflows entry has a push, pull_request or schedule trigger", () => {
  const files = allRendered();
  assert.ok(files.length >= 28, `rendered ${files.length} files`);
  for (const file of files) {
    const keys = onKeys(file.content);
    assert.ok(keys.length > 0, `${file.label} declares a trigger`);
    for (const key of FORBIDDEN_TRIGGERS) assert.ok(!keys.includes(key), `${file.label} must not render on.${key} (got ${keys.join(", ")})`);
    assert.ok(!/^ {0,4}(push|pull_request|pull_request_target|schedule):/m.test(file.content), `${file.label} has no trigger-shaped key`);
  }
});

test("each gate-dispatched lane declares the gate's three required string inputs, a run-name and validates them first", () => {
  const files = allRendered().filter((file) => GATE_DISPATCH_LANES.includes(file.lane) && !(file.lane === "release-candidate" && file.manifest.profile === "rust-hybrid"));
  const lanes = new Set(files.map((file) => file.lane));
  for (const lane of GATE_DISPATCH_LANES) assert.ok(lanes.has(lane), `lane ${lane} was rendered`);
  for (const file of files) {
    assert.deepEqual(onKeys(file.content), ["workflow_dispatch"], `${file.label} is dispatch-only`);
    const inputs = dispatchInputs(file.content);
    assert.deepEqual(inputs.slice(0, 3), GATE_INPUTS, `${file.label} declares the three inputs in the gate's order`);
    for (const name of GATE_INPUTS) {
      const block = inputBlock(file.content, name);
      assert.ok(block.includes("        type: string\n") && block.includes("        required: true\n"), `${file.label} ${name} is a required string`);
    }
    assert.ok(file.content.includes("run-name: ${{ github.workflow }} of ${{ inputs.expected_sha }} (request ${{ inputs.request_id }})"), `${file.label} names the run`);
    // bogusyogi/rightkit#2259: `rightkit-gate --to ci` finds the run the gate started by its request id in the
    // run name. The rendered name, as GitHub would fill it in, must be one the door's own matcher reads.
    const requestId = "01797006195202780000-a1b2c3";
    const runName = /^run-name: (.+)$/m.exec(file.content)[1]
      .replace("${{ github.workflow }}", "ci").replace("${{ inputs.expected_sha }}", "a".repeat(40)).replace("${{ inputs.request_id }}", requestId);
    assert.ok(!runName.includes("${{"), `${file.label}: every expression of the run name is filled in (${runName})`);
    assert.ok(runNameCarries(runName, requestId), `${file.label}: the door finds the request id in "${runName}"`);
    assert.ok(!runNameCarries(runName, `${requestId}9`) && !runNameCarries(runName, requestId.slice(1)), `${file.label}: and no other id`);
    // The inputs are checked in the guard job, through env only.
    const guard = section(file.content, "private-repo-guard");
    assert.ok(guard.includes("- name: Validate the gate dispatch"), `${file.label} validates the dispatch in the guard`);
    assert.ok(guard.includes("RIGHT_GIT_REQUEST_ID: ${{ inputs.request_id }}") && guard.includes("RIGHT_GIT_EXPECTED_SHA: ${{ inputs.expected_sha }}") && guard.includes("RIGHT_GIT_EXPECTED_TREE: ${{ inputs.expected_tree }}"));
    assert.ok(guard.includes("^[A-Za-z0-9][A-Za-z0-9._:-]{0,127}$"), "request_id pattern is the gate's");
    assert.equal((guard.match(/\^\[0-9a-f\]\{40\}\$/g) ?? []).length, 2, "sha and tree are 40 lowercase hex");
    const script = guard.slice(guard.indexOf("        run: |", guard.indexOf("Validate the gate dispatch")));
    assert.ok(!script.includes("${{"), `${file.label} interpolates no input into the script text`);
  }
});

test("the ciIncremental seeding input stays an optional extra beside the three", () => {
  const ci = renderAll(MANIFESTS.hybridIncremental).find((file) => file.lane === "ci").content;
  assert.deepEqual(dispatchInputs(ci), [...GATE_INPUTS, "seed_rust_cache"]);
  const seed = inputBlock(ci, "seed_rust_cache");
  assert.ok(seed.includes("type: boolean") && seed.includes("default: false") && !seed.includes("required: true"));
  assert.ok(!dispatchInputs(renderAll(MANIFESTS.hybrid).find((file) => file.lane === "ci").content).includes("seed_rust_cache"));
});

test("every checkout of the repository itself takes inputs.expected_sha", () => {
  for (const file of allRendered()) {
    const gated = GATE_DISPATCH_LANES.includes(file.lane) && !(file.lane === "release-candidate" && file.manifest.profile === "rust-hybrid");
    if (!gated && !file.lane.startsWith("workflow:")) continue;
    if (file.lane.startsWith("workflow:") && file.filename === "matrix.yml") continue;
    const lines = file.content.split("\n");
    const checkouts = lines.map((line, index) => ({ line, index })).filter(({ line }) => /uses: actions\/checkout@/.test(line));
    assert.ok(checkouts.length > 0, `${file.label} checks out the repository`);
    for (const { index } of checkouts) {
      const stepEnd = lines.findIndex((line, at) => at > index && /^ {6}- /.test(line));
      const body = lines.slice(index, stepEnd < 0 ? undefined : stepEnd).join("\n");
      // The gate's own source is another repository: it takes the gate's pinned commit, never the dispatched one.
      if (body.includes(`\n          repository: ${RUSTRIGHT_GATE.repository}\n`)) {
        assert.ok(body.includes(`\n          ref: ${RUSTRIGHT_GATE.commit}\n`), `${file.label} line ${index + 1}: the gate's checkout takes its pinned commit`);
        continue;
      }
      assert.ok(body.includes("\n          ref: ${{ inputs.expected_sha }}"), `${file.label} line ${index + 1}: checkout takes inputs.expected_sha`);
    }
    assert.ok(!/ref: \$\{\{ (github\.sha|inputs\.source_revision)/.test(file.content), `${file.label} checks out no other revision`);
  }
});

test("the check job verifies the tree right after its checkout, before every other step", () => {
  const files = allRendered().filter((file) => GATE_DISPATCH_LANES.includes(file.lane) && !(file.lane === "release-candidate" && file.manifest.profile === "rust-hybrid"));
  for (const file of files) {
    const check = section(file.content, "check");
    const steps = check.split(/\n {6}- /).slice(1);
    assert.ok(steps[0].startsWith("uses: actions/checkout@"), `${file.label}: the first step is the checkout`);
    assert.ok(steps[1].startsWith("name: Verify the checked-out tree is the one the gate passed"), `${file.label}: the tree check is the second step`);
    const tree = steps[1];
    assert.ok(tree.includes("RIGHT_GIT_EXPECTED_TREE: ${{ inputs.expected_tree }}") && tree.includes("git rev-parse 'HEAD^{tree}'"), "compares HEAD^{tree} with inputs.expected_tree");
    assert.ok(tree.includes("git rev-parse HEAD") && tree.includes("exit 1"), "compares the commit and stops the job");
    assert.ok(!tree.slice(tree.indexOf("run: |")).includes("${{"), "no input reaches the script text");
    assert.ok(check.indexOf("rightkit-gate") > check.indexOf("Verify the checked-out tree"), "the tree is verified before class A");
    assert.ok(check.includes("rightkit-gate --to preflight --commit HEAD"), `${file.label}: invoke the preflight of the installed gate`);
    assert.doesNotMatch(file.content, /rightkit-gate\s+--to(?:=|\s+)ci(?:-only)?\b/, "a hosted job must never dispatch CI again");
    // Every other job still needs the check job.
    const withNeeds = file.content.split(/\n {2}(?=[A-Za-z][A-Za-z0-9-]*:\n)/).slice(1);
    assert.ok(withNeeds.some((job) => /needs: .*\bcheck\b/.test(job)), `${file.label}: a job needs check`);
  }
  // The same holds for the check job of a workflows entry: the tree step follows the checkout in the build job.
  const custom = renderAll({ ...NODE_BASE, lanes: ["ci"], workflows: { custom: WORKFLOWS.custom } }).find((file) => file.lane === "workflow:custom").content;
  const build = section(custom, "build");
  const steps = build.split(/\n {6}- /).slice(1);
  assert.ok(steps[0].startsWith("uses: actions/checkout@") && steps[1].startsWith("name: Verify the checked-out tree"));
});

test("a rust-hybrid release-candidate keeps its own dispatch contract and the node one drops the tag push", () => {
  const hybrid = renderAll(MANIFESTS.hybrid).find((file) => file.lane === "release-candidate").content;
  assert.deepEqual(onKeys(hybrid), ["workflow_dispatch"]);
  assert.ok(hybrid.includes("      version:\n") && hybrid.includes("      source_revision:\n") && !hybrid.includes("expected_tree"));
  assert.ok(!checkJob(MANIFESTS.hybrid, "release-candidate").includes("Verify the checked-out tree"));
  const node = renderAll(MANIFESTS.node).find((file) => file.lane === "release-candidate").content;
  assert.ok(!node.includes("tags:") && !node.includes("github.sha"), "no tag push; the candidate is never built from the pushed commit");
  assert.ok(node.includes("          ref: ${{ inputs.expected_sha }}\n"));
  const source = inputBlock(node, "source_revision");
  assert.ok(source.includes("required: false"), "source_revision is optional");
  assert.ok(node.includes('"$RIGHT_GIT_SOURCE_REVISION" = "$RIGHT_GIT_EXPECTED_SHA"'), "a given source_revision must equal expected_sha");
  // publish-npm starts on the release event, which is not a push, pull request or schedule trigger.
  assert.deepEqual(onKeys(renderAll(MANIFESTS.node).find((file) => file.lane === "publish-npm").content), ["release"]);
});

test("concurrency groups by the dispatched commit and supersede runs only for dispatches on the default branch", () => {
  const ci = renderAll(MANIFESTS.node).find((file) => file.lane === "ci").content;
  assert.ok(ci.includes("group: ${{ github.workflow }}-${{ github.ref_name == github.event.repository.default_branch && github.run_id || inputs.expected_sha }}"));
  assert.ok(ci.includes("cancel-in-progress: ${{ github.ref_name != github.event.repository.default_branch }}"));
  const supersede = section(ci, "supersede");
  assert.ok(supersede.includes("    if: ${{ github.event_name == 'workflow_dispatch' && github.ref_name == github.event.repository.default_branch }}\n"));
  assert.ok(supersede.includes("event=workflow_dispatch") && !supersede.includes("event=push"), "compares dispatched runs of the branch");
  assert.ok(supersede.includes("      actions: write\n"), "the supersede job keeps its single write permission");
  assert.ok(section(ci, "test").includes("group: ${{ github.ref_name == github.event.repository.default_branch && format('{0}-main-{1}-{2}'"));
  assert.ok(!/github\.event_name == 'push'|github\.event_name == 'pull_request'/.test(ci));
  const queue = renderAll(MANIFESTS.nodeQueue);
  const queued = queue.find((file) => file.lane === "ci").content;
  assert.ok(queued.includes("group: ${{ github.workflow }}-${{ github.ref_name == github.event.repository.default_branch && github.ref || inputs.expected_sha }}"));
  assert.ok(!queued.includes("\n  supersede:\n"), "queue mode renders no supersede job");
  const swift = queue.find((file) => file.lane === "swift-check").content;
  assert.ok(swift.includes("cancel-in-progress: ${{ github.ref_name != github.event.repository.default_branch }}"));
  const plainSwift = renderAll(MANIFESTS.node).find((file) => file.lane === "swift-check").content;
  assert.ok(plainSwift.includes("group: ${{ github.workflow }}-${{ inputs.expected_sha }}\n  cancel-in-progress: true"));
  // The decision rule itself is unchanged: a young, failing or unstarted older run is cancelled; one past the grace is kept.
  assert.equal(decideSupersede({ run: { status: "queued" }, nowMs: 0 }).cancel, true);
  assert.equal(decideSupersede({ run: { status: "in_progress", run_started_at: new Date(0).toISOString() }, jobs: [{ conclusion: "failure" }], medianMs: 1000, nowMs: 5000 }).cancel, true);
  assert.equal(decideSupersede({ run: { status: "in_progress", run_started_at: new Date(0).toISOString() }, medianMs: 1000, nowMs: 900 }).cancel, false);
});

test("cache saves follow a dispatch on the default branch's own tip, and the default branch alone", () => {
  const rule = "github.ref_name == github.event.repository.default_branch && inputs.expected_sha == github.sha";
  const incremental = renderAll(MANIFESTS.hybridIncremental).find((file) => file.lane === "ci").content;
  const plain = renderAll(MANIFESTS.hybrid).find((file) => file.lane === "ci").content;
  // Item 139: the cache is the gate's home, in both modes, and only a green job on the default branch's own tip saves it.
  for (const [mode, content] of [["ciIncremental", incremental], ["plain", plain]]) {
    assert.ok(content.includes(`if: \${{ success() && ${rule} }}`), `${mode}: the gate home's save follows a green dispatch of the default branch's tip`);
    assert.ok(content.includes(`if: \${{ needs.ci.result == 'success' && ${rule} }}`), `${mode}: the prune job follows it`);
    assert.ok(!content.includes("save-if:") && !content.includes("Swatinem/rust-cache"), `${mode}: no rust-cache step in the ci workflow`);
  }
  assert.ok(incremental.includes("SEED: ${{ github.event_name == 'workflow_dispatch' && inputs.seed_rust_cache }}"), "a seeding dispatch still admits a cold build on any ref");
  // The last-green marker and the Rust change detection use the dispatched commit, not the workflow ref's tip.
  assert.ok(plain.includes("RIGHT_GIT_EXPECTED_SHA: ${{ inputs.expected_sha }}") && !plain.includes("GITHUB_SHA") && !plain.split(rule).join("").includes("github.sha"), "github.sha appears only in the save rule");
  assert.ok(!/pull_request|github\.event_name != /.test(plain));
});

/** The jobs of a rendered workflow: [name, text], each from its header to the next job's. */
function jobsOf(content) {
  const start = content.indexOf("\njobs:\n");
  assert.ok(start >= 0, "the workflow has jobs");
  const body = content.slice(start + "\njobs:\n".length);
  const heads = [...body.matchAll(/^ {2}([A-Za-z][A-Za-z0-9_-]*):\n/gm)];
  return heads.map((head, at) => [head[1], body.slice(head.index, at + 1 < heads.length ? heads[at + 1].index : undefined)]);
}
const stepsOf = (job) => job.split(/\n(?= {6}- )/).slice(1).map((step) => `${step.replace(/\n+$/, "")}\n`);
const callsDoor = (step) => /^ {6}(?:- | {2})run: [^\n]*rightkit-gate\b/m.test(step);

test("the gate the door runs and the gate the runners build are one commit (bogusyogi/orthic#36 RK-01)", () => {
  assert.match(GATE_COMMIT, /^[0-9a-f]{40}$/);
  assert.equal(GATE_COMMIT, RUSTRIGHT_GATE.commit, "packages/release/gate/gate-pin.mjs and RUSTRIGHT_GATE.commit move together");
  const { gate } = JSON.parse(readFileSync(path.resolve(here, "../../infrastructure/rightkit-cli/internal/policy/policy.json"), "utf8"));
  assert.equal(gate.repository, RUSTRIGHT_GATE.repository);
  assert.equal(gate.commit, GATE_COMMIT, "the CLI workflow generator must pin the same gate as the door");
  // The CLI's reference applications are generated from that policy. A pin moved without regenerating them left
  // two of them fetching an older gate. Only the CLI's own Go test compared them, and no job ran it (14 December 2026).
  const apps = path.resolve(here, "../../infrastructure/rightkit-cli/testdata/apps");
  const fetched = [];
  for (const file of readdirSync(apps, { recursive: true }).filter((f) => f.endsWith(path.join(".github", "workflows", "gate.yml")))) {
    const text = readFileSync(path.join(apps, file), "utf8");
    for (const [, commit] of text.matchAll(/fetch bogusyogi\/rustright "\$RUNNER_TEMP\/gate-src" ([0-9a-f]{40})/g)) fetched.push([file, commit]);
  }
  assert.ok(fetched.length >= 2, "no reference application builds the gate");
  for (const [file, commit] of fetched) assert.equal(commit, GATE_COMMIT, `${file} fetches another gate: regenerate the reference applications`);
});

test("every job that calls the door carries the pinned gate, RK_GATE and GATE_HOME before the call (rightkit#2264, item 139)", () => {
  assert.match(RUSTRIGHT_GATE.commit, /^[0-9a-f]{40}$/, "the gate is pinned by a full commit id");
  assert.match(RUSTRIGHT_GATE.setupGo, /^actions\/setup-go@[0-9a-f]{40}$/, "the Go toolchain's action is pinned by commit");
  const seen = [];
  for (const file of allRendered()) {
    for (const [job, text] of jobsOf(file.content)) {
      const steps = stepsOf(text);
      const doors = steps.map((step, at) => (callsDoor(step) ? at : -1)).filter((at) => at >= 0);
      if (!doors.length) {
        assert.ok(!text.includes("rightkit-gate"), `${file.label} ${job}: the door is named outside a step this test reads`);
        continue;
      }
      seen.push(`${file.label} ${job}`);
      const where = `${file.label}, job ${job}`;
      const checkout = steps.findIndex((step) => step.includes(`\n          repository: ${RUSTRIGHT_GATE.repository}\n`));
      const setupGo = steps.findIndex((step) => step.startsWith(`      - uses: ${RUSTRIGHT_GATE.setupGo}\n`));
      const build = steps.findIndex((step) => step.startsWith(`      - name: ${GATE_ON_RUNNER_STEP_NAME}\n`));
      assert.ok(checkout >= 0 && setupGo > checkout && build > setupGo, `${where}: the gate's checkout, Go and build, in that order`);
      assert.ok(build < doors[0], `${where}: the gate is built before the first door call`);
      assert.ok(steps[checkout].includes(`\n          ref: ${RUSTRIGHT_GATE.commit}\n`), `${where}: the checkout takes the pinned commit`);
      assert.ok(steps[checkout].includes("\n          persist-credentials: false\n") && steps[checkout].includes("\n          path: .rustright-gate\n"), `${where}: beside the repository, with no credential kept`);
      assert.ok(steps[setupGo].includes(`\n          go-version: ${JSON.stringify(RUSTRIGHT_GATE.goVersion)}\n`), `${where}: the Go version is named`);
      const run = steps[build];
      const standard = run.indexOf('go build -trimpath -buildvcs=false -o "$RUNNER_TEMP/gate-bin/gate-standard$exe" ./standard');
      const floor = run.indexOf("node --input-type=commonjs <<'FLOOR'");
      assert.ok(standard > 0 && floor > standard && floor < run.indexOf("rm -rf .rustright-gate"), where);
      assert.ok(run.includes('execFileSync("cargo", ["fetch", "--locked", "--manifest-path", manifest]'), where);
      assert.ok(run.includes(GATE_FLOOR_SCRIPT.split("\n").map((line) => "          " + line).join("\n") + "\n          FLOOR\n"), where);
      assert.ok(!/if:/.test(run) && !/if:/.test(steps[checkout]) && !/if:/.test(steps[setupGo]), `${where}: the gate steps have no condition`);
      assert.ok(run.includes(`go build -trimpath -buildvcs=false -ldflags "-X main.commit=${RUSTRIGHT_GATE.commit}" -o "$RUNNER_TEMP/gate-bin/gate$exe" .`), `${where}: built from the pinned source and told its own commit (gate version must report the pin)`);
      assert.ok(run.includes('echo "RK_GATE=$RUNNER_TEMP/gate-bin/gate$exe" >> "$GITHUB_ENV"'), `${where}: RK_GATE names the built gate`);
      assert.ok(run.includes('echo "GATE_HOME=$RUNNER_TEMP/gate-home" >> "$GITHUB_ENV"'), `${where}: GATE_HOME is a folder of this run's own`);
      assert.ok(run.includes("rm -rf .rustright-gate"), `${where}: the gate's source is gone before the door reads the tree`);
      assert.ok(!/\$\{\{/.test(run), `${where}: no expression in the script`);
      // Nothing after the build may point the door at another gate or home.
      for (const step of steps.slice(build + 1)) assert.ok(!/\b(RK_GATE|GATE_HOME)\b\s*[:=]/.test(step), `${where}: a later step sets RK_GATE or GATE_HOME`);
    }
  }
  // The check job of each lane that has one, the rust-hybrid ci job and the rust-hybrid regenerate job.
  for (const expected of ["node/ci.yml check", "node/qualification.yml check", "node/package-smoke.yml check", "node/release-candidate.yml check", "node/swift-check.yml check", "node/publish-npm.yml check", "hybrid/ci.yml check", "hybrid/ci.yml ci", "hybrid/release-candidate.yml check", "hybrid/regenerate.yml regenerate", "hybridIncremental/ci.yml ci"]) {
    assert.ok(seen.includes(expected), `${expected} calls the door (found: ${seen.join("; ")})`);
  }
});

test("the hosted floor uses the exact native path and digest and refuses a missing checker", (t) => {
  const temp = mkdtempSync(path.join(os.tmpdir(), "rk floor "));
  t.after(() => rmSync(temp, { recursive: true, force: true }));
  const bin = path.join(temp, "gate-bin");
  const file = path.join(bin, process.platform === "win32" ? "gate-standard.exe" : "gate-standard");
  const floor = path.join(temp, "gate-home", "floor.json");
  const pin = () => spawnSync(process.execPath, ["--input-type=commonjs"], {
    env: { ...process.env, RUNNER_TEMP: temp }, input: GATE_FLOOR_SCRIPT, encoding: "utf8",
  });
  mkdirSync(bin);
  assert.notEqual(pin().status, 0);
  for (const bytes of ["initial checker", "updated checker"]) {
    writeFileSync(file, bytes);
    const result = pin();
    assert.equal(result.status, 0, result.stderr);
    assert.deepEqual(JSON.parse(readFileSync(floor, "utf8")), {
      cmd: [file], sha256: [createHash("sha256").update(bytes).digest("hex")],
    });
  }
});

test("the gate on the runner names no compiler wrapper: W1 is untouched (item 139 (3))", () => {
  for (const file of allRendered()) assert.ok(!/sccache|RUSTC_WRAPPER|rustc-wrapper|RUSTC_WORKSPACE_WRAPPER/i.test(file.content), file.label);
});

test("rust-cache never saves from a failed or stopped job, in any lane (orthic#36 item 137)", () => {
  let steps = 0;
  for (const [name, manifest] of Object.entries(MANIFESTS)) {
    for (const file of renderAll(manifest)) {
      assert.ok(!/cache-on-failure:\s*["']?true/.test(file.content), `${name}/${file.filename} lets rust-cache save from a failed job`);
      // Stated on every step, not left to the action's default: its post step runs on `success() || env.CACHE_ON_FAILURE == 'true'`.
      for (const step of file.content.split(/\n(?= {6}- )/).filter((text) => /uses: Swatinem\/rust-cache@/.test(text))) {
        steps += 1;
        assert.match(step, /\n {10}cache-on-failure: false\n/, `${name}/${file.filename}`);
      }
    }
  }
  assert.ok(steps >= 2, `the walk found ${steps} rust-cache steps`);
});

test("no cache is saved from a failed or stopped job: every save step runs on success alone (items 137 and 139 (2))", () => {
  let saves = 0;
  for (const file of allRendered()) {
    for (const step of file.content.split(/\n(?= {6}- )/).filter((text) => /uses: actions\/cache\/save@/.test(text))) {
      saves += 1;
      assert.ok(!/always\(\)|failure\(\)|cancelled\(\)/.test(step), `${file.label}: a cache save that runs after a failure`);
    }
    // actions/cache (restore and save in one) saves in its post step on success only; rust-cache is held above.
  }
  assert.ok(saves >= 4, `the walk found ${saves} cache save steps`);
});

test("defaultBranch stays a valid key: it names the remote ref the check job fetches, and renders no branch filter", () => {
  for (const key of ["nodeTrunk", "hybridTrunk"]) {
    const ci = renderAll(MANIFESTS[key]).find((file) => file.lane === "ci").content;
    assert.ok(ci.includes("refs/remotes/origin/trunk"), `${key} fetches the manifest's default branch ref`);
    assert.ok(!ci.includes("branches:"), `${key} renders no branch filter`);
    assert.deepEqual(onKeys(ci), ["workflow_dispatch"]);
  }
});

test("workflows entries: push and pull_request stay valid manifest input and render as the gate's dispatch", () => {
  const rendered = Object.fromEntries(renderAll({ ...NODE_BASE, lanes: ["ci"], workflows: WORKFLOWS }).map((file) => [file.lane, file.content]));
  for (const name of ["custom", "custom-push-only", "swift-host"]) {
    const content = rendered[`workflow:${name}`];
    assert.deepEqual(onKeys(content), ["workflow_dispatch"], name);
    assert.deepEqual(dispatchInputs(content), GATE_INPUTS, name);
    assert.ok(content.includes("RIGHT_GIT_EXPECTED_SHA: ${{ inputs.expected_sha }}"), `${name} exposes the built commit`);
    assert.ok(content.includes("group: ${{ github.workflow }}-${{ inputs.expected_sha }}"), `${name} groups by the commit`);
  }
  assert.ok(rendered["workflow:custom"].includes("name: out-${{ inputs.expected_sha }}"), "{sha} in an artifact name is the built commit");
  // A dispatch-matrix workflow was dispatch-only already and keeps its own inputs.
  assert.deepEqual(onKeys(rendered["workflow:matrix"]), ["workflow_dispatch"]);
  assert.deepEqual(dispatchInputs(rendered["workflow:matrix"]), ["target"]);
});

test("the rendered tree is deterministic: two renders of one manifest are byte-identical", () => {
  const first = renderAll(MANIFESTS.hybridIncremental).map((file) => file.content).join("\n");
  const second = renderAll(MANIFESTS.hybridIncremental).map((file) => file.content).join("\n");
  assert.equal(first, second);
});
