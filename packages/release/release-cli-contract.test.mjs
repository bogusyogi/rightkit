import "./test-support/broker-guard.mjs";
import { tempRoot } from "./test-support/temp-roots.mjs";
import assert from "node:assert/strict";
import { mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { assertWindowsVerification as assertVerification } from "./sign-windows.mjs";
import { COMMAND_TABLE, DISPATCH_SCRIPTS } from "./command-table.mjs";
import { desktopPublicationCheckout, desktopPublisher } from "./desktop-publication.mjs";

const root = path.dirname(fileURLToPath(import.meta.url));
const cli = path.join(root, "cli", "right-release.mjs");
const build = path.join(root, "build-release.mjs");
const upload = path.join(root, "upload-release.mjs");
const githubRelease = path.join(root, "github-release.mjs");
const uploadGate = path.join(root, "github-upload-gate.mjs");
const publishUpdate = path.join(root, "publish-update.mjs");
const signWindows = path.join(root, "sign-windows.mjs");

test("CLI routes build and release only to the build state machine", () => {
  assert.equal(DISPATCH_SCRIPTS.get("build"), "build-release.mjs");
  assert.equal(DISPATCH_SCRIPTS.get("release"), "build-release.mjs");
});

test("CLI advertises build-only --skip-checks", () => {
  const source = readFileSync(cli, "utf8");
  assert.match(source, /build \[--platform mac\|win\] \[--skip-checks\]/);
});

test("CLI routes upload and legacy publish only to the upload state machine", () => {
  assert.equal(DISPATCH_SCRIPTS.get("upload"), "upload-release.mjs");
  assert.equal(COMMAND_TABLE.publish[0], "upload-release.mjs");
});

test("upload dry-run cannot write a provider-bound verified marker", () => {
  const source = readFileSync(upload, "utf8");
  assert.match(source, /if \(!dryRun\)\s+writeJson\(verifiedMarker,/);
  assert.match(source, /verified-\$\{tier\}-github-releases\.json/);
});

test("upload records the published version only after a live publication, never on a dry run", () => {
  const source = readFileSync(upload, "utf8");
  // upload-release.mjs has no replay path any more (it only writes the verified marker), so the check is on the live record alone. The version record moved behind afterPublishR (after-publish.mjs), which runs only for a live publication and keeps a failed record from failing it.
  assert.match(source, /if \(!dryRun\) \{[\s\S]*?afterPublishR\(\{\s*recordArgs:/);
  assert.match(readFileSync(path.join(root, "after-publish.mjs"), "utf8"), /record = recordPublishedVersion/);
});

test("build is tier-neutral and rejects a tier before touching a repository", () => {
  const result = spawnSync(process.execPath, [build, "--platform", "win", "--tier", "patch"], {
    cwd: tempRoot("right-build-cli-"),
    encoding: "utf8",
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /build is tier-neutral/i);
});

test("build enforces primary-checkout and build-input cleanliness guards", () => {
  const source = readFileSync(build, "utf8");
  // The primary-worktree and clean-source checks are release-source-identity.mjs assertReleaseSource (R1 unchanged without a door split).
  assert.match(source, /assertReleaseSource\(releaseSource, \{ commandId: "right-release build", skipCleanCheck: true \}\)/);
  assert.match(source, /dirtyBuildInputs\(repoRoot,/);
  assert.match(source, /dirty files can change the packaged app/i);
});

const desktopHost = { darwin: "mac", win32: "win" }[process.platform];

test("upload enforces the same primary-checkout vault", { skip: desktopHost ? false : "desktop publication runs only on a mac or win host" }, () => {
  const base = tempRoot("right-upload-checkout-");
  const primary = path.join(base, "primary");
  const linked = path.join(base, "linked");
  mkdirSync(primary);
  const git = (...args) => {
    const result = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", ...args], { cwd: primary, encoding: "utf8", windowsHide: true });
    assert.equal(result.status, 0, result.stderr);
    return result.stdout.trim();
  };
  git("init", "-q", "-b", "main");
  writeFileSync(path.join(primary, "right-release.config.json"), "{}\n");
  git("add", "-A");
  git("commit", "-q", "-m", "fixture");
  const releaseId = `fixture-1.0.0-${git("rev-parse", "HEAD").slice(0, 8)}`;
  const checkout = (cwd) => desktopPublicationCheckout({ cwd, configName: "right-release.config.json", releaseId, platform: desktopHost, tier: "patch" });
  assert.equal(checkout(primary).releaseId, releaseId);
  writeFileSync(path.join(primary, "untracked.txt"), "dirty\n");
  assert.throws(() => checkout(primary), /requires a clean working tree/);
  rmSync(path.join(primary, "untracked.txt"));
  git("worktree", "add", "-q", "-b", "side", linked);
  assert.throws(() => checkout(linked), /primary Git worktree/);
  assert.match(readFileSync(upload, "utf8"), /await authorizeGitHubUpload\(/);
  assert.match(readFileSync(uploadGate, "utf8"), /sealed release was built from a different commit than the current checkout/);
});

test("upload requires an explicit patch or update tier before reading a release", () => {
  const result = spawnSync(process.execPath, [upload, "--platform", "win", "--release", "fixture-1.0.0-deadbeef"], {
    cwd: tempRoot("right-upload-cli-"),
    encoding: "utf8",
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /tier is required.*patch\|update/i);
});

test("GitHub upload delegates platform trust verification to the shared release lane", () => {
  const uploadSource = readFileSync(upload, "utf8");
  const githubSource = readFileSync(path.join(root, "github-release.mjs"), "utf8");
  const signingSource = readFileSync(signWindows, "utf8");
  assert.match(uploadSource, /publishGitHubRelease/);
  assert.match(githubSource, /sign-windows\.mjs/);
  assert.match(githubSource, /--verify-only/);
  assert.doesNotMatch(uploadSource, /CLOUDFLARE_API_TOKEN|wrangler|R2/i);
  assert.match(signingSource, /verifyOnly/);
  assert.match(signingSource, /\["verify", "\/pa", "\/v", file\]/);
});

test("Windows signer verification accepts CRLF subjects and retains identity checks", () => {
  const valid = "Signing Certificate Chain:\r\n\tIssued to: Fixture Root\r\n\t\tIssued to: Damned Ventures LLC  \r\nTimestamp: present\r\nSuccessfully verified\r\n";
  assert.equal(JSON.stringify(assertVerification("fixture.exe", valid)), JSON.stringify({
    authenticode: "Valid",
    subject: "CN=Damned Ventures LLC",
    timestampPresent: true,
  }));
  assert.throws(
    () => assertVerification("fixture.exe", valid.replace("Damned Ventures LLC", "Other Company")),
    /subject must be Damned Ventures LLC/,
  );
  assert.throws(
    () => assertVerification("fixture.exe", valid.replace("Damned Ventures LLC", "damned ventures llc")),
    /subject must be Damned Ventures LLC/,
  );
  assert.throws(
    () => assertVerification("fixture.exe", valid.replace("Timestamp: present", "")),
    /timestamp is missing/,
  );
  assert.throws(
    () => assertVerification("fixture.exe", valid.replace("Successfully verified", "Verification failed")),
    /did not report Valid/,
  );
});

test("upload uses GitHub CLI and never invokes the R2 runner", () => {
  const source = readFileSync(upload, "utf8");
  const githubSource = readFileSync(path.join(root, "github-release.mjs"), "utf8");
  assert.match(githubSource, /run\("gh", \["release", "upload"/);
  assert.doesNotMatch(source, /wrangler|CLOUDFLARE_API_TOKEN|RIGHTAPPS_API_URL/i);
  assert.doesNotMatch(source, /\bnpx\b/);
});

test("upload accepts only explicit GitHub Releases product distribution", () => {
  // The provider and repository rules live in the shared gate; neither entry point may restate or bypass them.
  const gate = readFileSync(uploadGate, "utf8");
  const source = readFileSync(upload, "utf8");
  assert.match(gate, /distribution\?\.provider !== "github-releases"/);
  assert.match(gate, /distribution\.repository is required for github-releases/);
  assert.match(gate, /--repo must match configured distribution\.repository/);
  assert.doesNotMatch(gate, /repositoryFromRemote/);
  assert.doesNotMatch(source, /repositoryFromRemote/);
  assert.doesNotMatch(source, /distribution\?\.provider/);
});

test("github --release requires an explicit patch or update tier before reading a release", () => {
  for (const tierArgs of [[], ["--tier", "minor"], ["--tier="], ["--tier", ""]]) {
    const result = spawnSync(process.execPath, [githubRelease, "--release", "fixture-1.0.0-deadbeef", "--platform", "win", ...tierArgs], {
      cwd: tempRoot("right-github-cli-"),
      encoding: "utf8",
    });
    assert.notEqual(result.status, 0, `accepted ${JSON.stringify(tierArgs)}`);
    assert.match(result.stderr, /right-release github: tier is required.*patch\|update/i);
  }
});

test("github --release with a tier passes the tier gate and is stopped by a later local check, not by the network", () => {
  const result = spawnSync(process.execPath, [githubRelease, "--release", "fixture-1.0.0-deadbeef", "--platform", "win", "--tier=patch", "--dry-run"], {
    cwd: tempRoot("right-github-cli-"),
    encoding: "utf8",
  });
  assert.notEqual(result.status, 0);
  assert.doesNotMatch(result.stderr, /tier is required/);
  assert.match(result.stderr, /^right-release github: /m);
});

test("github --release authorizes through the upload gate before it plans or contacts GitHub", () => {
  const source = readFileSync(githubRelease, "utf8");
  const main = source.slice(source.indexOf("const realOrSelf"));
  assert.match(main, /import\("\.\/github-upload-gate\.mjs"\)/);
  assert.match(main, /authorizeGitHubUpload\(\{ command: "right-release github", tier,/);
  assert.match(main, /authorizeGitHubUpload\([\s\S]*prepareGitHubRelease\([\s\S]*publishGitHubRelease\(plan, options\)/);
  assert.doesNotMatch(main, /\|\|= repositoryFromRemote/);
  // The library entry points stay policy-free; only the command-line main block carries the gate.
  assert.doesNotMatch(source.slice(0, source.indexOf("const realOrSelf")), /authorizeGitHubUpload/);
});

test("github --addon refuses --tier and --config instead of ignoring them", () => {
  const result = spawnSync(process.execPath, [githubRelease, "--addon", "membrane.config.mjs", "--platform", "win", "--tier", "patch"], {
    cwd: tempRoot("right-github-cli-"),
    encoding: "utf8",
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /--tier and --config apply to --release only/);
});

test("publish-update accepts only explicit r2-rightapps or github-releases distribution", () => {
  for (const distribution of [{ provider: "s3" }, {}]) {
    assert.throws(() => desktopPublisher({ distribution }), /distribution\.provider must be r2-rightapps or github-releases/);
  }
  const source = readFileSync(publishUpdate, "utf8");
  // One signing path: the github lane reuses the sealed signatures and builds no signer or key of its own.
  assert.doesNotMatch(source, /tauri signer|TAURI_SIGNING_PRIVATE_KEY/);
});
