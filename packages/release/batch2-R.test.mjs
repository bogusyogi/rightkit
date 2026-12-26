import assert from "node:assert/strict";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { digestBytes } from "./publication-artifacts.mjs";
import { buildLatestJson, publishGitHubUpdaterRelease } from "./github-updater-release.mjs";
import { main as admitSeal } from "./gate-admission-fill.mjs";
import { reportInstalledQa } from "./release-qa-audit.mjs";
import { installSigningAgent, SIGNING_AGENT_RUNTIME_FILES } from "./signing-agent-install.mjs";
import { signingAgentPaths } from "./rightkit-signing-agent.mjs";
import { signWindowsFiles, windowsSigningContext } from "./sign-windows.mjs";
import { afterPublishR } from "./after-publish.mjs";

// A stand-in gh that answers as GitHub does for a draft: its tag is "not found", the owner's list shows it, and a second create
// for the tag is refused. Options: publicFirst (a public release exists), draftFirst (a draft exists), failUploadOnce (the first
// upload is interrupted), corruptAfterClobber (the read-back of latest.json serves other bytes).
function fakeGhR({ publicFirst = false, draftFirst = false, failUploadOnce = false, corruptAfterClobber = false } = {}) {
  const calls = [];
  const remote = new Map();
  const state = { release: publicFirst ? { draft: false } : draftFirst ? { draft: true } : null, creates: 0, failUpload: failUploadOnce, corrupt: false };
  const run = (command, args, { allowFailure = false } = {}) => {
    calls.push(args);
    const ok = (output = "") => (allowFailure ? { ok: true, output } : output);
    const fail = (error) => {
      if (allowFailure) return { ok: false, output: "", error };
      throw new Error(error);
    };
    const [group, verb] = args;
    if (group === "release" && verb === "view") return state.release && !state.release.draft ? ok("{}") : fail("release not found");
    if (group === "release" && verb === "list") return ok(JSON.stringify(state.release ? [{ tagName: "v1.0.0", isDraft: state.release.draft }] : []));
    if (group === "release" && verb === "create") {
      if (state.release) return fail("HTTP 422: already_exists");
      state.release = { draft: args.includes("--draft") };
      state.creates += 1;
      return ok();
    }
    if (group === "release" && verb === "edit") {
      if (!state.release) return fail("release not found");
      state.release.draft = !args.includes("--draft=false");
      return ok();
    }
    if (group === "release" && verb === "upload") {
      if (state.failUpload) { state.failUpload = false; return fail("network: upload interrupted"); }
      for (const file of args.filter((value) => path.isAbsolute(value))) remote.set(path.basename(file), readFileSync(file));
      if (args.includes("--clobber") && corruptAfterClobber) state.corrupt = true;
      return ok();
    }
    if (group === "release" && verb === "download") {
      if (!state.release) return fail("release not found");
      const name = args[args.indexOf("--pattern") + 1];
      if (!remote.has(name)) return fail("no assets match the file pattern");
      const bytes = name === "latest.json" && state.corrupt ? Buffer.from("{}") : remote.get(name);
      writeFileSync(path.join(args[args.indexOf("--dir") + 1], name), bytes);
      return ok();
    }
    throw new Error(`unexpected gh call: ${args.join(" ")}`);
  };
  return { run, calls, state };
}

function publishR(gh) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-"));
  const file = path.join(dir, "Ember.app.tar.gz");
  writeFileSync(file, "mac bundle");
  const evidence = { file, sha256: digestBytes(Buffer.from("mac bundle")), sizeBytes: 10 };
  const latest = buildLatestJson({
    version: "1.0.0", notes: "n", pubDate: "1",
    platforms: { "darwin-aarch64": { signature: "sig", url: "https://github.com/Orthic-Labs/ember/releases/download/v1.0.0/Ember.app.tar.gz" } },
  });
  return publishGitHubUpdaterRelease({
    repo: "Orthic-Labs/ember", tag: "v1.0.0", title: "t", notes: "n", assets: [{ file, evidence }], latest,
    stateDir: path.join(dir, "state"), commit: "a".repeat(40), run: gh.run,
  });
}

// P194: a GitHub release is a draft until its files and latest.json are there and verified.
test("P194 the GitHub release is created as a draft", () => {
  const gh = fakeGhR();
  publishR(gh);
  const create = gh.calls.find((args) => args[0] === "release" && args[1] === "create");
  assert.ok(create, "a release is created");
  assert.ok(create.includes("--draft"), `release create must pass --draft: ${create.join(" ")}`);
});

test("P194 the release is made public only after its assets and verified latest.json", () => {
  const gh = fakeGhR();
  publishR(gh);
  const publicAt = gh.calls.findIndex((args) => args[0] === "release" && args[1] === "edit" && args.includes("--draft=false"));
  assert.ok(publicAt >= 0, "the release is made public with gh release edit --draft=false");
  const lastUpload = gh.calls.findLastIndex((args) => args[0] === "release" && args[1] === "upload");
  const lastDownload = gh.calls.findLastIndex((args) => args[0] === "release" && args[1] === "download");
  assert.ok(publicAt > lastUpload, "publication comes after the last upload, latest.json included");
  assert.ok(publicAt > lastDownload, "publication comes after latest.json is read back and verified");
});

// P194 second try: the draft a first try left is found in the list, used, and never replaced by a second release.
test("P194 a second try goes on with the draft of the first try and makes no second release", () => {
  const gh = fakeGhR({ failUploadOnce: true });
  assert.throws(() => publishR(gh), /upload interrupted/);
  assert.equal(gh.state.release.draft, true, "the first try leaves a draft, which no client is served");
  const result = publishR(gh);
  assert.equal(gh.state.creates, 1, "one release is created in all");
  assert.equal(result.status, "updated");
  assert.equal(gh.state.release.draft, false, "the second try makes the draft public at the end");
});

// P194 item 3: when a public release's latest.json read-back fails after the replace, the error says what is live.
test("a failed read-back after the latest.json replace says the new manifest is live on a public release", () => {
  const gh = fakeGhR({ publicFirst: true, corruptAfterClobber: true });
  assert.throws(() => publishR(gh), (error) => /replaced with the new manifest \(sha256 [0-9a-f]{64}\) and its read-back failed/.test(error.message)
    && /already public, so clients are served the new latest.json now/.test(error.message));
});

test("a failed read-back on a draft says no client is served it", () => {
  const gh = fakeGhR({ draftFirst: true, corruptAfterClobber: true });
  assert.throws(() => publishR(gh), (error) => /still a draft, so no client is served it/.test(error.message));
});

// P196: after a live publish, a failed record does not stop retention and does not turn the publish into a failed one.
test("P196 a record that fails after a live publish is reported as live, and retention still runs", () => {
  const warnings = [];
  const retained = [];
  const result = afterPublishR({
    recordArgs: { app: "ember" },
    retainArgs: { root: "/r" },
    record: () => { throw new Error("retention lock is held by a live owner"); },
    retain: (args) => retained.push(args),
    warn: (line) => warnings.push(line),
  });
  assert.equal(result.recorded, false);
  assert.deepEqual(retained, [{ root: "/r" }], "retention ran after the failed record");
  assert.match(warnings.join("\n"), /^published; the version record was not written \(retention lock is held/);
});

test("P196 a retention failure after a live publish is reported as published, but ...", () => {
  assert.throws(
    () => afterPublishR({ recordArgs: {}, retainArgs: {}, record: () => {}, retain: () => { throw new Error("2 GiB bound"); }, warn: () => {} }),
    (error) => /^published, but 2 GiB bound/.test(error.message),
  );
});

// P200: admit-seal with no sealed release of the commit is a refusal (exit 1), not a pass.
test("P200 admit-seal with no sealed release of the commit exits 1", () => {
  const repo = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-admit-"));
  const out = [];
  const err = [];
  const code = admitSeal(["--repo", repo, "--commit", "a".repeat(40)], {
    out: (line) => out.push(line),
    err: (line) => err.push(line),
    readStored: () => { throw new Error("the gate must not be asked when there is no sealed release"); },
  });
  assert.equal(code, 1, `exit code, out: ${out.join(" | ")}, err: ${err.join(" | ")}`);
  assert.match(err.join("\n"), /no sealed release/);
});

test("P200 admit-seal with a sealed release that already holds gateAdmission still exits 0", () => {
  const repo = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-admit-"));
  const commit = "b".repeat(40);
  const sealedDir = path.join(repo, ".right-release", "sealed", "rel-1", "sealed-1");
  mkdirSync(sealedDir, { recursive: true });
  writeFileSync(path.join(sealedDir, "release-manifest.json"), JSON.stringify({ commit, gateAdmission: { entries: [] } }));
  const err = [];
  const code = admitSeal(["--repo", repo, "--commit", commit], { out: () => {}, err: (line) => err.push(line) });
  assert.equal(code, 0, err.join(" | "));
});

// P256: the installed QA text says what happens, which is only a report: it does not say publication stops.
test("P256 the installed QA report does not say that nothing is published", () => {
  const repo = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-qa-"));
  const lines = [];
  const manifest = { releaseId: "ember-1.0.0-aaaaaaaa", app: "ember", version: "1.0.0", commit: "a".repeat(40), files: [] };
  const result = reportInstalledQa(
    { repoRoot: repo, manifest, platform: "mac", configName: "right-release.config.mjs", releaseConfigSha256: "0".repeat(64), sealedPackageSha256: [] },
    { log: (line) => lines.push(line), policy: { policy: {} } },
  );
  const report = lines.join("\n");
  assert.equal(result.passed, false, "no receipt exists, so the report says not passed");
  assert.match(report, /no installed QA receipt/);
  assert.doesNotMatch(report, /nothing is published/);
  assert.match(report, /publication does not depend on it/);
});

// P197: a stop that fails leaves the running agent's files as they were.
test("P197 a failed stop of the old signing agent leaves its runtime files unchanged", () => {
  const home = realpathSync(mkdtempSync(path.join(os.tmpdir(), "rk-agent-test-")));
  const paths = signingAgentPaths(home);
  mkdirSync(paths.runtime, { recursive: true });
  for (const name of SIGNING_AGENT_RUNTIME_FILES) writeFileSync(path.join(paths.runtime, name), "previous copy", { mode: 0o600 });
  const run = (command, args) => {
    if (command === "/usr/bin/which") return { status: 0, stdout: "/usr/local/bin/pnpm\n" };
    if (command === "/usr/bin/getconf") return { status: 1, stdout: "" };
    if (args[0] === "bootout") return { status: 1, stdout: "", stderr: "denied" };
    return { status: 0, stdout: "" };
  };
  assert.throws(
    () => installSigningAgent({ home, uid: process.getuid(), username: "fixture", platform: "darwin", run, managedRoot: path.join(home, "managed"), health: () => { throw new Error("unused"); } }),
    { code: "MAC_SIGNING_AGENT_INSTALL_FAILED" },
  );
  for (const name of SIGNING_AGENT_RUNTIME_FILES) assert.equal(readFileSync(path.join(paths.runtime, name), "utf8"), "previous copy", name);
});

// QA informs: the help text says so, and an installed QA refusal, even in refuse mode, is reported without stopping the publisher.
test("QA help says the installed PASS is reported and never blocks publication", () => {
  const help = readFileSync(new URL("./cli/right-release.mjs", import.meta.url), "utf8");
  assert.doesNotMatch(help, /blocks publication in either mode/);
  assert.match(help, /QA informs and never blocks publication/);
});

test("an installed QA refusal in refuse mode is reported and publication goes on", () => {
  const repo = mkdtempSync(path.join(os.tmpdir(), "right-b2-R-qa-refuse-"));
  const lines = [];
  const manifest = { releaseId: "ember-1.0.0-aaaaaaaa", app: "ember", version: "1.0.0", commit: "a".repeat(40), files: [] };
  const refuse = { policy: { apps: { ember: { mode: "refuse", since: "2026-12-01", set_by: "owner" } } } };
  const result = reportInstalledQa(
    { repoRoot: repo, manifest, platform: "mac", configName: "right-release.config.mjs", releaseConfigSha256: "0".repeat(64), sealedPackageSha256: [] },
    { log: (line) => lines.push(line), policy: refuse },
  );
  assert.equal(result.passed, false);
  assert.match(lines.join("\n"), /publication does not depend on it/);
});

// P198: the receipt names each file as soon as it is signed and verified, so a run cut off after the first file keeps a record of it.
function signingCtxR(signedCount) {
  const SIGNTOOL = "C:\\tools\\signtool.exe";
  const DLIB = "C:\\tools\\Azure.CodeSigning.Dlib.dll";
  const REPORT = (file) => `File: ${file}\nSigning Certificate Chain:\n    Issued to: Microsoft ID Verified Code Signing PCA\n        Issued to: Damned Ventures LLC\nSuccessfully verified: ${file}\nThe signature is timestamped: Oct 30 2026\n`;
  let signs = 0;
  const run = (cmd, args) => {
    if (args[0] === "verify") return { status: 0, stdout: REPORT(args.at(-1)), stderr: "" };
    if (signs++ >= signedCount) throw new Error("run cut off");
    return { status: 0, stdout: "Successfully signed\n", stderr: "" };
  };
  const ctx = windowsSigningContext({
    processEnv: { AZURE_SIGNTOOL_PATH: SIGNTOOL, AZURE_CODESIGN_DLIB_PATH: DLIB, AZURE_ARTIFACT_SIGNING_ENDPOINT: "https://eus.codesigning.azure.net", AZURE_ARTIFACT_SIGNING_ACCOUNT: "acct", AZURE_ARTIFACT_SIGNING_PROFILE: "prof", PATH: "C:\\x" },
    run, exists: (file) => [SIGNTOOL, DLIB].includes(file) || existsSync(file), platform: "win32", userEnvReader: () => "", quiet: true,
  });
  // The offline credential read is stubbed, as sign-windows.test.mjs does: the PEM it reads needs a private key.
  ctx.checkCredential = () => ({ ok: true, problems: [], warnings: [], notAfter: null, daysLeft: null });
  return ctx;
}

test("P198 the Windows signing receipt names a file signed before the run is cut off", () => {
  const dir = realpathSync(mkdtempSync(path.join(os.tmpdir(), "right-b2-R-sign-")));
  const first = path.join(dir, "one.exe");
  const second = path.join(dir, "two.exe");
  writeFileSync(first, "one");
  writeFileSync(second, "two");
  const receipt = path.join(dir, "receipt.json");
  assert.throws(() => signWindowsFiles([first, second], { ctx: signingCtxR(1), receiptPath: receipt }), /run cut off/);
  assert.ok(existsSync(receipt), "the receipt exists after the first file");
  const written = JSON.parse(readFileSync(receipt, "utf8"));
  assert.deepEqual(written.files.map((item) => item.file), [first]);
});
