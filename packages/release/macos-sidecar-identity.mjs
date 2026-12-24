import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { macBundleAppPath } from "./cargo-target.mjs";

export class SidecarIdentityError extends Error {}
const fail = (message) => { throw new SidecarIdentityError(message); };

function commandOutput(run, command, args) {
  const result = run(command, args, { encoding: "utf8" });
  if (result.status !== 0) fail(`${command} ${args.join(" ")} failed: ${result.stderr?.trim() || `exit ${result.status}`}`);
  return `${result.stdout ?? ""}${result.stderr ?? ""}`.trim();
}

function assertBundleId(run, app, expected, label) {
  const plist = path.join(app, "Contents", "Info.plist");
  if (!existsSync(plist)) fail(`${label} Info.plist is missing`);
  const actual = commandOutput(run, "/usr/libexec/PlistBuddy", ["-c", "Print :CFBundleIdentifier", plist]);
  if (actual !== expected) fail(`${label} identifier must be ${expected}, got ${actual || "<missing>"}`);
}

function assertSignatureId(run, file, expected, label) {
  const match = commandOutput(run, "codesign", ["-dv", "--verbose=4", file]).match(/^Identifier=([^\n]+)$/m)?.[1];
  if (match !== expected) fail(`${label} identifier must be ${expected}, got ${match || "<missing>"}`);
}

function unsignedDigest(run, file) {
  const scratchRoot = mkdtempSync(path.join(os.tmpdir(), "rk-sidecar-identity-"));
  const scratch = path.join(scratchRoot, path.basename(file));
  try {
    writeFileSync(scratch, readFileSync(file));
    const result = run("codesign", ["--remove-signature", scratch], { encoding: "utf8" });
    if (result.status !== 0) fail(`unable to remove signature for unsigned digest: ${result.stderr?.trim() || "codesign failed"}`);
    return createHash("sha256").update(readFileSync(scratch)).digest("hex");
  } finally {
    rmSync(scratchRoot, { recursive: true, force: true });
  }
}

export function findPreviousSealed(sealedRoot, currentReleaseId) {
  if (!existsSync(sealedRoot)) return null;
  const candidates = [];
  for (const release of readdirSync(sealedRoot, { withFileTypes: true })) {
    if (!release.isDirectory() || release.name === currentReleaseId) continue;
    const candidate = path.join(sealedRoot, release.name, "mac");
    if (existsSync(path.join(candidate, "release-manifest.json"))) candidates.push(candidate);
  }
  return candidates.sort((left, right) => statSync(right).mtimeMs - statSync(left).mtimeMs)[0] ?? null;
}

export function checkSidecarIdentity({
  appRoot,
  appPath,
  appName,
  appId,
  sidecarPath,
  sidecarId,
  sidecarLabel = "sidecar",
  receiptKind,
  previousSealed,
  acknowledgedDigest,
  env = process.env,
  platform = process.platform,
  run = spawnSync,
}) {
  if (platform !== "darwin") fail("must run on macOS");
  const scratch = [];
  const extract = (archive, prefix) => {
    const root = mkdtempSync(path.join(os.tmpdir(), prefix));
    scratch.push(root);
    commandOutput(run, "tar", ["-xzf", archive, "-C", root]);
    return path.join(root, `${appName}.app`);
  };
  try {
    let app = path.resolve(appRoot, appPath);
    if (!existsSync(app)) {
      const updater = path.join(appRoot, `${appName}.app.tar.gz`);
      if (existsSync(updater)) app = extract(updater, "rk-sidecar-candidate-");
    }
    const sidecar = path.join(app, sidecarPath);
    if (!existsSync(sidecar)) fail(`missing candidate ${sidecarLabel}: ${sidecar}`);
    assertBundleId(run, app, appId, "candidate app");
    assertSignatureId(run, sidecar, sidecarId, `candidate ${sidecarLabel}`);
    const current = unsignedDigest(run, sidecar);
    const sealedRoot = env.RIGHT_RELEASE_SEALED_DIR
      ? path.resolve(env.RIGHT_RELEASE_SEALED_DIR, "..", "..")
      : path.join(appRoot, ".right-release", "sealed");
    const prior = previousSealed
      ? path.resolve(appRoot, previousSealed)
      : findPreviousSealed(sealedRoot, env.RIGHT_RELEASE_RELEASE_ID);
    let previous = null;
    let result = "baseline";
    if (prior) {
      const manifestPath = path.join(prior, "release-manifest.json");
      if (!existsSync(manifestPath)) fail(`prior sealed manifest is missing: ${manifestPath}`);
      const manifest = JSON.parse(readFileSync(manifestPath, "utf8"));
      const updater = (manifest.files ?? []).find((file) => /\.app\.tar\.gz$/i.test(file.name));
      if (!updater) fail(`prior sealed release has no app updater archive: ${prior}`);
      const archive = path.join(prior, updater.name);
      const priorApp = extract(archive, "rk-sidecar-previous-");
      if (!existsSync(priorApp)) fail(`prior updater archive has no ${appName}.app: ${archive}`);
      assertBundleId(run, priorApp, appId, "prior sealed app");
      const priorSidecar = path.join(priorApp, sidecarPath);
      if (!existsSync(priorSidecar)) fail(`prior sealed app has no ${sidecarLabel}: ${archive}`);
      assertSignatureId(run, priorSidecar, sidecarId, `prior sealed ${sidecarLabel}`);
      previous = unsignedDigest(run, priorSidecar);
      if (previous === current) result = "unchanged";
      else if (acknowledgedDigest === current) result = "changed_acknowledged";
      else {
        fail([
          `unexpected unsigned ${sidecarLabel} digest change before seal`,
          `previous=${previous}`,
          `current=${current}`,
          `intentional ${sidecarLabel} changes must be reviewed and explicitly acknowledged in the release packet`,
        ].join("\n"));
      }
    }
    const receiptPath = path.join(path.dirname(sealedRoot), "receipts", `${receiptKind}.json`);
    mkdirSync(path.dirname(receiptPath), { recursive: true });
    writeFileSync(receiptPath, `${JSON.stringify({
      schema: 1,
      kind: receiptKind,
      appBundleId: appId,
      engineIdentifier: sidecarId,
      engineRelativePath: sidecarPath,
      currentUnsignedSha256: current,
      previousSealed: prior ? path.relative(appRoot, prior) : null,
      previousUnsignedSha256: previous,
      result,
      checkedAt: new Date().toISOString(),
    }, null, 2)}\n`);
    return { current, previous, result, receiptPath };
  } finally {
    for (const root of scratch) rmSync(root, { recursive: true, force: true });
  }
}

/**
 * The guard as a release config's `preSeal` command: `--app` names the bundle to check (default: the release build of
 * `target`) and `--previous-sealed` the sealed release to compare with. Prints one line under `label`; a refused change
 * sets exit code 1.
 */
export function runSidecarIdentityGuard({ label, manifestPath, target, ...identity }, {
  argv = process.argv, check = checkSidecarIdentity, log = console.log, error = console.error,
} = {}) {
  const valueAfter = (flag) => {
    const index = argv.indexOf(flag);
    return index >= 0 ? argv[index + 1] : null;
  };
  try {
    const outcome = check({
      ...identity,
      appPath: valueAfter("--app")
        ?? macBundleAppPath(path.join(identity.appRoot, manifestPath), { profile: "release", target, product: identity.appName }),
      previousSealed: valueAfter("--previous-sealed"),
    });
    log(`${label}: ${outcome.previous ? "unchanged" : "baseline"} unsigned=${outcome.current}`);
  } catch (problem) {
    if (!(problem instanceof SidecarIdentityError)) throw problem;
    error(`${label}: ${problem.message}`);
    process.exitCode = 1;
  }
}
