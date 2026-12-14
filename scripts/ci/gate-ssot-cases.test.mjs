// Exercise production decisions on repository inputs. None of these cases
// starts a build, probes a signer, uses credentials or sends an upload.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { RULES } from "../preflight.mjs";
import { FILES_ROWS, WINDOWS_NSIS_SIGNING_CONTRACT } from "../../packages/release/admission-files.mjs";
import { COMPILE_STAGE_DEFER, HOST_ROWS } from "../../packages/release/admission-host.mjs";
import { aa14 } from "../../packages/release/app-acceptance-lines.mjs";
import { commitMessageProblems } from "../../packages/release/app-check.mjs";
import { managedInputs } from "./gate-preflight.mjs";
import { scanDist } from "../../packages/release/dist-scan.mjs";
import { resolveGitHubDistribution } from "../../packages/release/github-upload-gate.mjs";
import { uploadVerifiedR2File } from "../../packages/release/r2-verified-upload.mjs";
import { assertInstalledQaAdmission, loadQaFloor, validateAppQaConfig } from "../../packages/release/release-qa-receipt.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
if (process.env.GATE_LANE === "check") {
  process.env.RK_RELEASE_PACKAGE_ROOT = managedInputs(root, process.env).release;
}
const { discoverRepo, renderGateJson } = await import("../../packages/release/app-sync.mjs");
const app = join(root, "e2e-app");
const config = JSON.parse(readFileSync(join(app, "right-release.config.json")));

test("L34 L101 defer signing until the selected target reaches a signing host", () => {
  for (const platform of ["mac", "win"]) {
    const rule = HOST_ROWS.find(r => r.id === "host-signing-" + platform);
    const target = platform === "win" ? { signingContract: WINDOWS_NSIS_SIGNING_CONTRACT } : config.targets.mac;
    const other = platform === "win" ? "mac" : "win";
    const context = { platform, target, env: {}, hostPlatform: other === "mac" ? "darwin" : "win32" };
    assert.deepEqual(rule.run({ ...context, env: { RK_ADMISSION_STAGE: "compile" } }), { notRun: COMPILE_STAGE_DEFER });
    // A non-signing host may defer this row. It cannot award a release pass.
    const wrongHost = rule.run(context);
    assert.ok(wrongHost.notRun);
    assert.notEqual(wrongHost.notRun, COMPILE_STAGE_DEFER);
    assert.ok(rule.run({ ...context, platform: other }).na);
  }
});

test("L46 private distribution validates the route and the exact bytes before upload", async () => {
  const rule = FILES_ROWS.find(r => r.id === "distribution-provider");
  assert.equal(config.distribution.provider, "r2-rightapps");
  for (const platform of ["mac", "win"]) {
    assert.equal(rule.run({ config, platform }), undefined);
    for (const provider of [undefined, "ftp"]) {
      const refused = rule.run({ config: { ...config, distribution: { provider } }, platform });
      assert.match(refused[0], /distribution\.provider/);
    }
  }
  assert.throws(() => resolveGitHubDistribution(config), /must be github-releases/);
  // Exercise the R2 file verifier with actual package bytes, never a signed
  // release. A dry run proves no more than the route and digest decisions.
  const file = join(root, "packages/release/package.json");
  const bytes = readFileSync(file);
  const evidence = { sizeBytes: bytes.length, sha256: createHash("sha256").update(bytes).digest("hex") };
  const dryRun = (key, input = file, seal = evidence) =>
    uploadVerifiedR2File(input, seal, key, "private", { dryRun: true, env: {} });
  const valid = await dryRun("manifest.json");
  assert.equal(valid.sha256, evidence.sha256);
  assert.equal(valid.sizeBytes, evidence.sizeBytes);
  await assert.rejects(dryRun("../manifest.json"), { code: "PUBLICATION_ROUTE_INVALID" });
  await assert.rejects(dryRun("manifest.json", join(app, "package.json")), { code: "PUBLICATION_HASH_MISMATCH" });
  await assert.rejects(dryRun("manifest.json", file, { ...evidence, sizeBytes: bytes.length - 1 }), { code: "PUBLICATION_SIZE_MISMATCH" });
});

test("L47 L45 installed QA requires journeys and a receipt beyond the build", () => {
  const { floor } = loadQaFloor();
  const validate = qa => validateAppQaConfig(qa, floor, "installed");
  assert.deepEqual(validate(config.qa), []);
  assert.ok(validate(undefined).length);
  const { journeys, ...withoutJourneys } = config.qa;
  assert.ok(journeys);
  assert.ok(validate(withoutJourneys).some(issue => issue.includes(floor.journeys.floorId)));
  for (const platform of ["mac", "win"]) {
    const manifest = { releaseId: config.app + "-missing-installed-qa" };
    assert.throws(() => assertInstalledQaAdmission({ repoRoot: app, manifest, platform, env: {} }),
      { code: "QA_ADMISSION_REFUSED", message: /no installed QA receipt/ });
  }
});

test("L87 the elapsed budget includes time outside recorded commands", () => {
  // RustRight diagnostic 49132254660, Windows seed 1, event 0, gate
  // window 1. These bounds exercise the comparator, never set a gate budget.
  const observed = { durationMs: 18_960, busyUnionMs: 10_688, commandSumMs: 6_343 };
  const judge = (durationMs, limit) => aa14([{ app: "lab", phase: "initial", durationMs }],
    { limitsMs: { lab: { initial: limit } } }).status;
  assert.equal(judge(observed.durationMs, observed.durationMs), "pass");
  assert.equal(judge(observed.durationMs, observed.busyUnionMs), "fail");
  assert.equal(judge(observed.durationMs, observed.commandSumMs), "fail");
  assert.equal(judge(undefined, observed.durationMs), "not measured");
});

test("L93 preflight enforces real contract citations only on applicable changes", () => {
  assert.equal(RULES.filter(r => r.id === "commit-citations" && r.gap === "G28").length, 1);
  // Actual message on RightKit 48b1925b2. Change just its citation, keeping
  // the contract file from this checkout as the authority for valid clauses.
  const issue = "Report failed hosted gate jobs after a passing Class A (#2345)";
  const contract = "docs/GATE-CONTRACT.md";
  const message = issue + "\n\nContract: " + contract + "#GC-A27";
  const check = (text, file = "packages/release/gate/go-door.mjs") => commitMessageProblems({
    message: text, files: [file], readContract: name => readFileSync(join(root, name), "utf8"),
  });
  assert.deepEqual(check(message), []);
  assert.deepEqual(check(issue, contract), []);
  assert.match(check(issue)[0].problem, /has no .*Contract:/);
  assert.match(check(message.replace("GC-A27", "GC-A27-deleted"))[0].problem, /no clause/);
  assert.match(check(message.replace("(#2345)", ""))[0].problem, /no issue/);
});

test("L171 app sync gives the checked-in Tauri frontend a build and an output", () => {
  const { gateJson } = renderGateJson(discoverRepo(app));
  const setup = gateJson.workspaces.flatMap(ws => ws.setup ?? []);
  const build = setup.filter(step => step.cmd === "pnpm exec vite build");
  assert.equal(build.length, 1);
  assert.ok(build[0].reads.includes("src") && build[0].reads.includes("index.html"));
  const { frontendDist } = JSON.parse(readFileSync(join(app, "src-tauri/tauri.conf.json"))).build;
  assert.deepEqual(build[0].outputs.map(output => join(app, output)), [join(app, "src-tauri", frontendDist)]);
  // The JSON input itself cannot substitute for an output directory.
  assert.throws(() => scanDist(join(app, "package.json")), /build first/);
});
