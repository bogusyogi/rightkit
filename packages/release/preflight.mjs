import { existsSync, lstatSync, readdirSync, readFileSync, statSync } from "node:fs";
import { inRepoCheckout, isOwnTree } from "./in-repo-app.mjs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { brokerManagedHost } from "./cargo-contract.mjs";
import { createOwnershipEvidence } from "./ownership-evidence.mjs";
import { isReleaseSource } from "./release-source-brand.mjs";
import { appRuntimeBudgetAdoptionCheck } from "./runtime-budgets.mjs";
import { isSwiftProject, resolveProjectType, targetUsesMsix } from "./project-type.mjs";
import { plantedTargets } from "./release-artifact-path.mjs";
import { preflightOwnershipScope } from "./ownership-scope.mjs";
import { assertVersionCommit } from "./release-version.mjs";
import { desktopUpdaterTrust } from "./desktop-updater-trust.mjs";
import { releasePolicyProblems } from "./release-policy.mjs";
import { lateStopChecks } from "./preflight-late-stops.mjs";

export const PREFLIGHT_OK = "ok";
export const PREFLIGHT_WARN = "warn";
export const PREFLIGHT_FAIL = "fail";

function ok(name, detail) {
  return { name, status: PREFLIGHT_OK, detail };
}
function warn(name, detail, fix) {
  return { name, status: PREFLIGHT_WARN, detail, fix };
}
function fail(name, detail, fix) {
  return { name, status: PREFLIGHT_FAIL, detail, fix };
}

export function findWindowsSdkTool(
  tool,
  { sdkRoot = "C:\\Program Files (x86)\\Windows Kits\\10\\bin", arch = "x64", readdir = readdirSync, exists = existsSync } = {},
) {
  if (!exists(sdkRoot)) return null;
  let entries;
  try {
    entries = readdir(sdkRoot);
  } catch {
    return null;
  }
  const candidates = entries
    .filter((entry) => /^10\.\d+(\.\d+)*$/.test(entry))
    .map((entry) => ({
      version: entry,
      segments: entry.split(".").map((part) => Number(part) || 0),
      toolPath: path.join(sdkRoot, entry, arch, tool),
    }))
    .filter((entry) => exists(entry.toolPath));
  if (candidates.length === 0) return null;
  candidates.sort((a, b) => {
    const length = Math.max(a.segments.length, b.segments.length);
    for (let index = 0; index < length; index += 1) {
      const diff = (b.segments[index] ?? 0) - (a.segments[index] ?? 0);
      if (diff !== 0) return diff;
    }
    return 0;
  });
  return candidates[0];
}

export function resolveWindowsPerl({
  env = process.env,
  exists = existsSync,
  candidates = ["C:\\Strawberry\\perl\\bin\\perl.exe", "C:\\Perl64\\bin\\perl.exe"],
} = {}) {
  const explicit = [env.OPENSSL_SRC_PERL, env.PERL].filter(Boolean);
  for (const candidate of [...explicit, ...candidates]) {
    if (exists(candidate)) return { perlPath: candidate, dir: path.win32.dirname(candidate) };
  }
  return null;
}

export function graphVendorsOpenssl(lockPath, { read = readFileSync, exists = existsSync } = {}) {
  if (!exists(lockPath)) return false;
  try {
    return /name = "openssl-src"/.test(read(lockPath, "utf8"));
  } catch {
    return false;
  }
}

export function nextFreeVersion(sealedDir, app, currentVersion, { readdir = readdirSync, exists = existsSync } = {}) {
  if (!exists(sealedDir)) return { taken: [], collision: false, suggestion: currentVersion };
  let entries = [];
  try {
    entries = readdir(sealedDir);
  } catch {
    return { taken: [], collision: false, suggestion: currentVersion };
  }
  const prefix = `${app}-`;
  const taken = new Set();
  for (const entry of entries) {
    if (!entry.startsWith(prefix)) continue;
    const version = entry.slice(prefix.length).split("-")[0];
    if (/^\d+\.\d+\.\d+$/.test(version)) taken.add(version);
  }
  if (!taken.has(currentVersion)) {
    return { taken: [...taken], collision: false, suggestion: currentVersion };
  }
  const [major, minor] = currentVersion.split(".").map(Number);
  let patch = Number(currentVersion.split(".")[2]);
  let suggestion = currentVersion;
  do {
    patch += 1;
    suggestion = `${major}.${minor}.${patch}`;
  } while (taken.has(suggestion));
  return { taken: [...taken], collision: true, suggestion };
}

export function nearestExisting(target) {
  let current = path.resolve(target);
  for (;;) {
    if (existsSync(current)) return current;
    const parent = path.dirname(current);
    if (parent === current) return null;
    current = parent;
  }
}

function freeDiskGb(targetPath) {
  if (process.platform === "win32") {
    const drive = path.parse(path.resolve(targetPath)).root.replace(/\\$/, "");
    const result = spawnSync(
      "powershell",
      ["-NoProfile", "-Command", `(Get-PSDrive -Name '${drive.replace(":", "")}').Free`],
      { encoding: "utf8", windowsHide: true },
    );
    const bytes = Number(String(result.stdout ?? "").trim());
    return Number.isFinite(bytes) && bytes > 0 ? bytes / 1024 ** 3 : null;
  }
  const result = spawnSync("df", ["-k", targetPath], { encoding: "utf8" });
  const line = String(result.stdout ?? "").trim().split("\n").at(-1) ?? "";
  const available = Number(line.split(/\s+/)[3]);
  return Number.isFinite(available) ? (available * 1024) / 1024 ** 3 : null;
}

function commandVersion(command, args = ["--version"]) {
  const result = spawnSync(command, args, { encoding: "utf8", windowsHide: true, shell: process.platform === "win32" });
  if (result.status !== 0) return null;
  return String(result.stdout ?? result.stderr ?? "").trim().split("\n")[0] || null;
}

// Doctor and the package worker must check the same target. Restoring an
// unsigned app under the compiler tripwire does not create a Cargo bridge.
export async function collectReleasePreflight({
  config, configPath, appRoot, repoRoot, platform, nativeLayout, target = config.targets?.[platform],
  pinnedCargoLocks = [], releaseSource = null, sourceRoot = repoRoot, artifactPaths = null,
  signOnly = false, dryRun = false, publishing = false, commit = releaseSource?.commit, lateStopDeps = {},
}) {
  let ownershipScope = null;
  let ownershipScopeError = null;
  try {
    ownershipScope = preflightOwnershipScope({ repoRoot: sourceRoot, appRoot, platform, target, nativeAssembly: config.nativeAssembly });
  } catch (error) {
    ownershipScopeError = error instanceof Error ? error.message : String(error);
  }
  const cargoLockPaths = [...new Set([
    ...(nativeLayout?.lockCandidates ?? []),
    ...pinnedCargoLocks,
    ...(config.cargoLocks ?? []).map((entry) => path.resolve(appRoot, entry)),
  ])];
  const checks = collectPreflight({
    platform, appRoot, repoRoot, releaseSource, configPath, commit, signOnly,
    app: config.app, version: config.version, splitTargets: artifactPaths,
    ownershipScope, ownershipScopeError, cargoLockPaths, nativeLayout, targetLink: nativeLayout?.targetLink,
    projectType: resolveProjectType({ appRoot, config, target }),
    rust: Boolean(nativeLayout) || cargoLockPaths.length > 0,
    bridge: Boolean(nativeLayout) && !signOnly,
    msix: targetUsesMsix(target) || (platform === "win" && Boolean(config.windows?.identity)),
  });
  if (config.releasePolicy !== undefined) {
    const { failures, warnings } = releasePolicyProblems({ config, appRoot });
    checks.push(failures.length
      ? fail("release-policy", failures.join("; "), "fix the release or Tauri configuration each message names")
      : ok("release-policy", "the release config meets its declared signing and QA policy"));
    for (const warning of warnings) checks.push(warn("release-policy", warning, "add the file before release verification"));
  }
  // A dry run and a sign-only preflight stay as they were: they ask no registry, store or agent.
  if (!signOnly && !dryRun) {
    checks.push(...await lateStopChecks({
      appRoot, repoRoot: releaseSource?.mode === "snapshot" ? releaseSource.checkout : repoRoot, platform, app: config.app, config,
      sealedDir: repoRoot ? path.join(repoRoot, ".right-release", "sealed") : null,
      freeGb: appRoot ? freeDiskGb(nearestExisting(appRoot) ?? appRoot) : null, commit, publishing, deps: lateStopDeps,
    }));
  }
  if (!["mac", "win"].includes(platform) || !target) return checks;
  if (target.updater?.artifacts?.length && target.updater.kind !== "appinstaller") {
    try {
      desktopUpdaterTrust({ config, target, appRoot, platform });
      checks.push(ok("updater-trust", "resolved the updater signing key for " + platform));
    } catch (error) {
      checks.push(fail("updater-trust", error.message, "align the selected client's updater public key with the release signing key"));
    }
  }
  return checks;
}

export function collectPreflight({
  platform,
  appRoot,
  repoRoot,
  env = process.env,
  app,
  version,
  commit,
  signOnly = false,
  configPath,
  cargoLockPaths = [],
  nativeLayout,
  targetLink,
  minFreeGb = Number.isFinite(Number(env.RIGHT_RELEASE_MIN_FREE_GB)) && Number(env.RIGHT_RELEASE_MIN_FREE_GB) > 0 ? Number(env.RIGHT_RELEASE_MIN_FREE_GB) : 25,
  versionProbe = commandVersion,
  isBrokerManagedHost = brokerManagedHost,
  ownership = true,
  ownershipEvidenceFactory = createOwnershipEvidence,
  ownershipScope = null,
  ownershipScopeError = null,
  runtimeBudgetAdoption = appRuntimeBudgetAdoptionCheck,
  freeDisk = freeDiskGb,
  projectType,
  rust = true,
  bridge = true,
  msix = false,
  findSdkTool = findWindowsSdkTool,
  releaseSource = null,
  splitTargets = null,
} = {}) {
  const checks = [];
  const windows = platform === "win" || platform === "win32";
  const swift = isSwiftProject(projectType);
  const noRust = swift || !rust;
  const noBridge = noRust || !bridge || signOnly;

  if (swift && !signOnly) {
    const swiftVersion = versionProbe("swift");
    checks.push(
      swiftVersion
        ? ok("swift", swiftVersion)
        : fail("swift", "swift was not found on PATH; SwiftPM apps build with the Swift toolchain", "install the pinned Swift toolchain (swift.org / Swift on Windows) and verify: swift --version"),
    );
  }

  if (appRoot && !noBridge && splitTargets?.mode === "split") {
    const planted = plantedTargets(appRoot, splitTargets.boundTargets);
    checks.push(
      planted.length
        ? fail("split-target", `RK_SPLIT_TARGET_PATH: ${planted.join(", ")} is in the commit or not ignored; a split binds its target outside the checkout`, "remove it from the commit (it is build output) and add the directory to .gitignore")
        : ok("split-target", splitTargets.boundTargets.length ? `target bound outside the snapshot: ${[...new Set(splitTargets.boundTargets.map((bound) => bound.dir))].join(", ")}` : "no target to bind"),
    );
  } else if (appRoot && !noBridge) {
    const target = targetLink ?? nativeLayout?.targetLink ?? path.join(appRoot, "src-tauri", "target");
    const targetLabel = nativeLayout?.targetPrefix || "src-tauri/target/";
    let entry = null;
    try {
      entry = lstatSync(target);
    } catch (error) {
      if (error?.code !== "ENOENT") throw error;
    }
    checks.push(
      !entry || entry.isSymbolicLink()
        ? ok("target-bridge", entry ? `${targetLabel} is a symbolic link` : `${targetLabel} is ready for the shared cache bridge`)
        : isBrokerManagedHost(env)
          ? ok("target-bridge", `${target} is a real directory; broker-managed host, left untouched`)
          : fail(
              "target-bridge",
              `${target} is a real directory; bridge setup will refuse it`,
              `run right-release cache migrate --config ${JSON.stringify(configPath ?? path.join(appRoot, "right-release.config.mjs"))} --dry-run, then repeat with --apply before building`,
            ),
    );
  }

  if (version && app && repoRoot && commit) {
    try {
      assertVersionCommit({ root: repoRoot, app, version, commit });
      checks.push(ok("version", `${version} can be sealed or resumed at ${commit}`));
    } catch (error) {
      checks.push(fail("version", error.message, "inspect the existing seal before selecting a version"));
    }
  } else if (version && app && repoRoot) {
    const sealedDir = path.join(repoRoot, ".right-release", "sealed");
    const sealed = nextFreeVersion(sealedDir, app, version);
    checks.push(
      sealed.collision
        ? fail(
            "version",
            `${app} ${version} is already sealed at ${sealedDir}; right-release will refuse to rebuild it`,
            `bump to ${sealed.suggestion} in package.json and ${nativeLayout?.manifestPrefix ?? "src-tauri/"}Cargo.toml, then re-run the legal notices generator`,
          )
        : ok("version", `${version} is free to build`),
    );
  }

  if (windows) {
    if (msix) {
      const makeappx = env.MAKEAPPX_PATH ? { version: "MAKEAPPX_PATH" } : findSdkTool("makeappx.exe");
      checks.push(
        makeappx
          ? ok("windows-sdk", `makeappx.exe from SDK ${makeappx.version}`)
          : fail(
              "windows-sdk",
              "msix target configured but no makeappx.exe found under any installed Windows 10/11 SDK",
              "install the Windows SDK, or set MAKEAPPX_PATH to an explicit makeappx.exe",
            ),
      );
    }

    const signtool = findSdkTool("signtool.exe");
    const signtoolMissing = "install the Windows SDK Build Tools, or set AZURE_SIGNTOOL_PATH";
    if (signtool) checks.push(ok("signtool", `signtool.exe from SDK ${signtool.version}`));
    else if (msix) checks.push(fail("signtool", "msix target configured but no signtool.exe found under any installed Windows SDK", signtoolMissing));
    else checks.push(warn("signtool", "no signtool.exe found under any installed Windows SDK", signtoolMissing));

    const vendorsOpenssl = !signOnly && !noRust && cargoLockPaths.some((lockPath) => graphVendorsOpenssl(lockPath));
    if (vendorsOpenssl) {
      const perl = resolveWindowsPerl({ env });
      checks.push(
        perl
          ? ok("perl", `${perl.perlPath} (prepended to PATH for the vendored OpenSSL build)`)
          : fail(
              "perl",
              "the dependency graph vendors OpenSSL, whose ./Configure needs a real Windows Perl, and none was found",
              "install Strawberry Perl (https://strawberryperl.com), or set OPENSSL_SRC_PERL to a Windows perl.exe. MSYS/Git-Bash perl will NOT work: it lacks Locale::Maketext::Simple",
            ),
      );
    }
  }

  if (noBridge) {
  } else if (isBrokerManagedHost(env)) {
    checks.push(ok("compiler-cache", "broker-managed; compiler-cache selection and status are recorded in build receipts"));
  } else {
    const sccache = versionProbe("sccache");
    checks.push(
      sccache
        ? ok("sccache", `${sccache} visible on shell PATH`)
        : warn("sccache", "sccache was not found by this shell PATH probe; cache availability is not determined here", null),
    );
  }

  if (appRoot) {
    const free = freeDisk(nearestExisting(signOnly ? appRoot : nativeLayout?.targetDir ?? appRoot) ?? appRoot);
    if (free === null) {
      checks.push(warn("disk", "could not determine free disk space", null));
    } else {
      checks.push(
        free < minFreeGb
          ? fail(
              "disk",
              `${free.toFixed(1)}GB free on the build drive, below the ${minFreeGb}GB floor`,
              "prune Rust target directories, or run right-release cache prune",
            )
          : ok("disk", `${free.toFixed(1)}GB free`),
      );
    }
  }

  if (appRoot && !noRust) {
    const adoption = runtimeBudgetAdoption({ appRoot, app, version, cargoLockPaths });
    if (adoption) checks.push(adoption);
  }

  if (repoRoot) {
    const gateToml = gateTomlCheck(releaseSource?.mode === "snapshot" ? releaseSource.snapshot : repoRoot);
    if (gateToml) checks.push(gateToml);
  }

  if (repoRoot && ownership && ownershipScopeError) {
    checks.push(fail("ownership", `ownership scope refused: ${ownershipScopeError}`, "fix the target's ownership scope configuration; the build refuses it too"));
  } else if (repoRoot && ownership) {
    if (releaseSource !== null && !isReleaseSource(releaseSource)) throw new Error("preflight: the release source was not resolved by resolveReleaseSource");
    const split = releaseSource?.mode === "snapshot" ? releaseSource : null;
    const gitRoot = split ? split.checkout : repoRoot;
    const workspace = existsSync(path.join(split ? split.snapshot : repoRoot, "tools", "rightkit", "packages", "release"));
    // RightKit's own test app is one folder of RightKit's repository: its ownership scan covers that folder, not RightKit's own crates.
    const ownFolder = workspace || Boolean(appRoot && inRepoCheckout(appRoot));
    checks.push(ownershipCheck(gitRoot, { scanRoot: ownFolder && appRoot ? appRoot : gitRoot, scope: ownershipScope, evidenceFactory: ownershipEvidenceFactory, ...(split ? { releaseSource: split } : {}) }));
  }

  return checks;
}

// RightKit-owned steps an app must not hand-write in its .gate.toml: the gate derives packaging from right-release.config.* and the
// journeys build from journeys.toml (gate R5). Matched per line, so app-specific keys and comments mentioning them in prose pass.
const GATE_OWNED_STEP = /^\s*(?:extra_)?package\s*=|^[^#\n]*\b(?:right-release|journeys-build)\b/m;
/** Is an app's .gate.toml hand-writing RightKit's package or journeys steps? Warn in 0.6.119 (apps migrate), refuse from 0.6.120. */
export function gateTomlCheck(repoRoot, { read = (file) => readFileSync(file, "utf8"), exists = existsSync, refuse = false, ownTree = isOwnTree } = {}) {
  const file = path.join(repoRoot, ".gate.toml");
  if (!exists(file)) return null;
  // RightKit's own repository is where these steps are defined (the gate exempts it too, standard.go R5). It is recognised as the tree
  // this package runs from, never by a file an app could add.
  if (ownTree(repoRoot)) return null;
  const hit = String(read(file)).split(/\r?\n/).find((line) => GATE_OWNED_STEP.test(line));
  if (!hit) return ok("gate-toml", ".gate.toml declares no RightKit-owned step");
  const detail = `.gate.toml hand-writes a RightKit-owned step (${hit.trim().slice(0, 120)}): the gate derives packaging from right-release.config and the journeys build from journeys.toml`;
  const fix = "delete from .gate.toml only the steps that run right-release (package, journeys-build) and the extra_reads naming right-release.config or journeys.toml; gate v0.6.7 derives them";
  return refuse ? fail("gate-toml", detail, fix) : warn("gate-toml", detail, fix);
}

export function ownershipCheck(repoRoot, options = {}) {
  let checked;
  const split = options.releaseSource?.mode === "snapshot" ? options.releaseSource : null;
  try { checked = (options.evidenceFactory ?? createOwnershipEvidence)(repoRoot, options.scanRoot ?? repoRoot, options.scope ?? null, ...(split ? [split] : [])); }
  catch (error) {
    const dirtyPaths = error?.blocked?.check === "clean-checkout" && Array.isArray(error.blocked.paths) ? error.blocked.paths : null;
    if (dirtyPaths) return fail("ownership", `ownership evidence failed: ${error.message}: ${dirtyPaths.join(", ")}`, "commit or park these files; a release builds only from a clean committed tree");
    return fail("ownership", `ownership evidence failed: ${error.message}`, "restore protected RightKit ownership trust and catalog");
  }
  const { result, evidence, floor } = checked;
  if (split && (evidence?.commit !== split.commit || (evidence?.tree !== undefined && evidence.tree !== split.tree))) {
    return fail("ownership", `ownership evidence is for commit ${String(evidence?.commit ?? "(none)").slice(0, 12)}, not the selected commit ${split.commit.slice(0, 12)}`, "the door run builds the selected commit's snapshot; re-run the door for that commit");
  }
  if (checked.ok) {
    const excepted = result.covered.length;
    const detail = excepted ? `no unapproved copies (${excepted} excepted findings)` : "no copies of RightKit-owned capabilities";
    return checked.enrollmentPending ? { ...warn("ownership", `${detail}; ${checked.warning}`, null), evidence, result, floor } : { ...ok("ownership", detail), evidence };
  }
  const first = result.violations[0];
  const detail = !floor.ok
    ? floor.problems.join("; ")
    : first
      ? `${result.violations.length} own cop${result.violations.length === 1 ? "y" : "ies"} of RightKit capabilities, e.g. ${first.fingerprint}${first.name ? ` (${first.name})` : ""} at ${first.file}${first.line ? `:${first.line}` : ""}`
      : result.problems[0] ?? result.coverage[0]?.reason ?? "ownership scan incomplete";
  return { ...fail("ownership", detail, "run: right-release ownership (move to RightKit, or add a dated entry to the repo exceptions file)"), evidence };
}

export function formatPreflight(checks) {
  const symbol = { [PREFLIGHT_OK]: "ok  ", [PREFLIGHT_WARN]: "WARN", [PREFLIGHT_FAIL]: "FAIL" };
  const lines = checks.map((check) => {
    const head = `  [${symbol[check.status]}] ${check.name}: ${check.detail}`;
    return check.fix && check.status !== PREFLIGHT_OK ? `${head}\n         fix: ${check.fix}` : head;
  });
  return lines.join("\n");
}

export function preflightFailures(checks) {
  return checks.filter((check) => check.status === PREFLIGHT_FAIL);
}

export function buildPathPrefix({ platform, env = process.env } = {}) {
  if (platform !== "win" && platform !== "win32") return null;
  const perl = resolveWindowsPerl({ env });
  return perl ? perl.dir : null;
}
