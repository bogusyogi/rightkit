#!/usr/bin/env node
import path from "node:path";
import { spawn } from "../background-process.mjs";
import { fileURLToPath } from "node:url";
import { assertReleaseExecutionAllowed } from "../execution-policy.mjs";
import { installSpawnLedger } from "../spawn-ledger.mjs";
import { hostUploadRefusalMessage } from "../host-upload-refusal.mjs";

const packageRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const commands = new Map([
  ["release", "build-release.mjs"],
  ["build", "build-release.mjs"],
  ["package", "build-release.mjs"],
  ["publish", "upload-release.mjs"],
  ["upload", "upload-release.mjs"],
  ["deps", "deps.mjs"],
  ["update", "outdated-command.mjs"],
  ["publish-update", "publish-update.mjs"],
  ["hardening", "hardeningscan.mjs"],
  ["harden", "hardeningscan.mjs"],
  ["hardeningscan", "hardeningscan.mjs"],
  ["sign-windows", "sign-windows.mjs"],
  ["sign-updater", "sign-updater.mjs"],
  ["sign-dev-artifact", "sign-dev-artifact.mjs"],
  ["sign-candidate", "sign-candidate.mjs"],
  ["engine-locate", "engine-locator.mjs"],
  ["stage-sidecar", "stage-sidecar-command.mjs"],
  ["nsis-template", "nsis-upgrade-template.mjs"],
  ["nsis-pack", "nsis-pack.mjs"],
  ["rustright-stage", "rustright-stage.mjs"],
  ["plugin-install", "plugin-delivery.mjs"],
  ["linux-publish", "linux-publish.mjs"],
  ["install-channels", "install-channels.mjs"],
  ["stage-xcframework", "stage-xcframework.mjs"],
  ["session-run", "interactive-session-run.mjs"],
  ["assemble-app", "assemble-app-command.mjs"],
  ["init", "init-command.mjs"],
  ["pe", "pe-content.mjs"],
  ["icons", "icon-pack.mjs"],
  ["recipe-build", "recipe-build.mjs"],
  ["signing-agent", "signing-agent-command.mjs"],
  ["create-mac-updater", "create-mac-updater.mjs"],
  ["mirror-root-artifact", "mirror-root-artifact.mjs"],
  ["test", "test-command.mjs"],
  ["web-build", "web-build.mjs"],
  ["build-helpers", "build-helpers-command.mjs"],
  ["license-notices", "npm-license-notices.mjs"],
  ["provision-model", "provision-model-bundle.mjs"],
  ["toolchain", "toolchain-swift.mjs"],
  ["github", "github-release.mjs"],
  ["cargo-target", "cargo-target.mjs"],
  ["qa", "release-qa-command.mjs"],
  ["ownership", "ownership-command.mjs"],
  ["ownership-approval", "ownership-approval-command.mjs"],
  ["ownership-report", "ownership-report-command.mjs"],
  ["ownership-mandatory", "ownership-mandatory-set.mjs"],
  ["adoption-evidence", "adoption-evidence.mjs"],
  ["swift-package", "swift-package-command.mjs"],
  ["bundle-scan", "runtime-bundle-scan.mjs"],
  ["check-release-dependencies", "release-dependencies-command.mjs"],
  ["dist-scan", "dist-scan.mjs"],
  ["identity-scan", "packaged-app-identity.mjs"],
  ["apple-profile-create", "apple-profile-create.mjs"],
  ["ios-credentials", "ios-credentials-command.mjs"],
]);

installSpawnLedger(); // GC-A27: record children when RK_GATE_SPAWN_LEDGER is set
const args = process.argv.slice(2);
const first = args[0];
// The commands that compile, package, sign, ship or inspect a release run the app check (../app-check.mjs, CHECKED_COMMANDS) in this
// process before they start a child. A red check prints its findings and exits 1; there is no flag that skips it.
const WORKTREE_COMPILES = new Set(["dev", "test", "stage-sidecar", "stage-xcframework"]);
// The commands that run inside a source split (source-split.mjs): the door's snapshot of a commit, with the checkout kept for the git
// context and every output. build, package, release and qa take their identity from release-source-identity.mjs (row 7.04): the selected
// commit's objects plus the door's verified snapshot, never the checkout's HEAD, status or branch (each re-proves it through
// assertReleaseSource). `upload` does so for the mobile platforms (the host's store upload); a desktop upload, publish and the signing
// commands still read the checkout's HEAD and refuse under a split rather than run on the wrong bytes.
// assemble-app and create-mac-updater are steps an app's release config runs INSIDE a split build (targets.<p>.prePackage, package, postSign). They
// read no HEAD, status or branch: assemble-app works on the snapshot's files, the stage-sidecar receipt and the build number the gate hands down
// (assembled-app.mjs commitCount, GC-A28), and create-mac-updater resolves its paths through the split artifact context (loadSplitArtifactContext).
// They were missing here, so every app that assembles its payload with assemble-app was refused at its first package step on a snapshot
// (Pulse, 2026-11-26: RK_SOURCE_SPLIT_UNSUPPORTED), and a mac target's create-mac-updater post-sign step would have been refused the same way.
const SPLIT_COMMANDS = new Set(["dev", "test", "stage-sidecar", "stage-xcframework", "web-build", "build", "package", "release", "qa", "assemble-app", "create-mac-updater"]);
const MOBILE_UPLOAD = (argv) => argv.some((a, i) => (a === "--platform" && ["ios", "android"].includes(argv[i + 1])) || a === "--platform=ios" || a === "--platform=android");
async function requireGreenCheck() {
  const { guardCommand, checkedCommandOf, checkModeFor, appDirectory } = await import("../app-check.mjs");
  const { readSourceSplit, SOURCE_SPLIT_UNSUPPORTED } = await import("../source-split.mjs");
  let split = null;
  try { split = readSourceSplit(); } catch (error) { console.error(`right-release: ${error.code ?? "RK_SOURCE_SPLIT"}: ${error.message}; nothing was started`); process.exit(2); }
  if (split) {
    // A flag-first call (`right-release --platform mac`) is a build with no command word.
    const key = checkedCommandOf(args) ?? (args[0]?.startsWith("-") ? "build" : null);
    if (checkModeFor(args) && !SPLIT_COMMANDS.has(key) && !(key === "upload" && MOBILE_UPLOAD(args))) {
      console.error(`right-release: ${SOURCE_SPLIT_UNSUPPORTED}: right-release ${key ?? args.join(" ")} cannot run from the snapshot of ${split.commit.slice(0, 12)} yet: it reads the checkout's clean HEAD (ownership evidence, source QA identity, the clean-source and dirty-input gates), and a dirty checkout or another commit must never reach it; nothing was started`);
      process.exit(2);
    }
    // The door run itself was proven by readSourceSplit (live, this checkout, this commit); the app rules read the commit from the checkout.
    // They read the gate's snapshot of that commit in place, and a pass is kept per commit tree and tier (guard-verdict.mjs): a gate run starts several of
    // these commands, and each one used to export the whole commit and run every rule again.
    const refusedSplit = guardCommand({ args, source: { repo: split.checkout, commit: split.commit, snapshot: split.snapshot, tree: split.tree, commonDir: split.commonDir } });
    if (!refusedSplit) return;
    for (const line of refusedSplit.lines) console.error(line);
    process.exit(refusedSplit.exitCode);
  }
  // One door (Adrian, 2026-10-25): a commit-bound command (build, package, release, qa, upload, publish, signing) runs only when
  // rightkit-gate --to launched it for HEAD, after class A and the compile stage passed.
  const checked = checkedCommandOf(args);
  // dev, test and stage-sidecar work on the uncommitted tree but compile, so they too run only under a door run
  // (rightkit-gate --to dev|test, class A on the working tree first).
  // Gate on the mode, not the key: a flag-first call (`right-release --platform mac`) is a build with no command word.
  if (checkModeFor(args) === "commit" || (checked && WORKTREE_COMPILES.has(checked))) {
    const { requireDoorRun } = await import("../gate-stages.mjs");
    const { spawnSync } = await import("../background-process.mjs");
    const cwd = appDirectory(args, process.cwd());
    const gitOut = (a) => { const r = spawnSync("git", a, { cwd, encoding: "utf8" }); return r.status === 0 ? r.stdout.trim() : ""; };
    const common = gitOut(["rev-parse", "--git-common-dir"]);
    // Outside a git repository the app check below refuses (nothing can be bound to a commit); inside one, only a door run admits.
    if (common) {
      const refusal = requireDoorRun({ commonDir: path.resolve(cwd, common), commit: gitOut(["rev-parse", "HEAD"]), command: `right-release ${checked ?? args.join(" ")}`.trim() });
      if (refusal) { console.error(`right-release: ${refusal}`); process.exit(2); }
    }
  }
  const refused = guardCommand({ args });
  if (!refused) return;
  for (const line of refused.lines) console.error(line);
  process.exit(refused.exitCode);
}
if (first === "dev") {
  await requireGreenCheck();
  import("../development.mjs").then(({ main }) => main(args.slice(1))).catch((error) => {
    console.error(`right-release dev: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
} else {
const githubBuildCommands = new Set(["release", "build", "package", "swift-package", "sign-windows", "sign-updater", "create-mac-updater", "cargo-target", "web-build", "test"]);

try {
  if (githubBuildCommands.has(first)
    || first?.startsWith("-")
    || (first === "addon" && args[1] === "build")
    || (first === "direct-release" && args[1] === "finalize")
    || (first === "dmg" && args[1] === "build")
    || first === "qualify"
    || (first === "publish" && ["cargo", "swift"].includes(args[1]))) {
    assertReleaseExecutionAllowed({ command: `right-release ${args.join(" ")}`.trim() });
  }
} catch (error) {
  console.error(`right-release: ${error.message}`);
  process.exit(125);
}

if (!first || first === "-h" || first === "--help") {
  printHelp();
  process.exit(0);
}

await requireGreenCheck();

if (first === "--version" || first === "-v") {
  run("release.mjs", ["--version"]);
} else if (first === "doctor") {
  if (args.includes("--all")) {
    runTest(["--test", path.join(packageRoot, "right-suite-contract.test.mjs")]);
  } else {
    run("release.mjs", ["--doctor", ...args.slice(1)]);
  }
} else if (first === "check") {
  // Exactly `rightkit-gate check` (one door): the app check, then every class A scan over the whole commit. The repository is the git
  // top-level of --config's folder, else the cwd.
  const { appDirectory } = await import("../app-check.mjs");
  const { main } = await import("../bin/rightkit-gate.mjs");
  process.exit(await main(["check", ...args.slice(1)], { cwd: appDirectory(args, process.cwd()) }));
} else if (first === "hooks" && args[1] === "install") {
  // One installer: `hooks install` is `rightkit-gate install-hook` run in the app. It writes no git hook: it retires the pre-push gate, the
  // forwarders and the ownership pre-commit hook an earlier release wrote (docs/GATE-CONTRACT.md: commit and push run no gate).
  const app = args.indexOf("--app");
  if (app >= 0 && (!args[app + 1] || args[app + 1].startsWith("-"))) {
    console.error("right-release hooks install: --app needs a directory");
    process.exit(2);
  }
  run("bin/rightkit-gate.mjs", ["install-hook"], { cwd: app >= 0 ? path.resolve(args[app + 1]) : process.cwd() });
} else if (first === "hooks") {
  run("ownership-hooks.mjs", args.slice(1));
} else if (first === "suite-doctor") {
  runTest(
    ["--test", path.join(packageRoot, "right-suite-contract.test.mjs")],
    "[right-release] suite-doctor passed",
  );
} else if (first === "cache") {
  run("cache-command.mjs", args.slice(1));
} else if (first === "disk") {
  run("disk-command.mjs", args.slice(1));
} else if (first === "install-app") {
  run("install-app.mjs", args.slice(1));
} else if (first === "dmg") {
  run("dmg-build.mjs", args.slice(1));
} else if (first === "apple") {
  run("apple-profile-renew.mjs", args.slice(1));
} else if (first === "qualify") {
  // Local qualification (default): both native hosts qualify the crates through the RustRight broker and a candidate is cut.
  // It uploads nothing; the approval commit and publish-reviewed.yml publish the pinned bytes (docs/CI.md "Local qualification").
  run("local-qualify.mjs", args.slice(1));
} else if (first === "publish-local") {
  // The local route (rightkit#1471): Class A on the exact pushed commit, then the Keychain token publishes that commit's bytes.
  if (args[1] === "cargo") run("publish-local-cargo.mjs", args.slice(2));
  else run("publish-local-npm.mjs", args.slice(1));
} else if (first === "publish") {
  const rest = args.slice(1);
  // RightKit crates and @rightkit packages reach a registry from CI only: publish.yml qualification, the approval
  // commit in ci/approved-artifacts.json, then publish-reviewed.yml uploads exactly the approved bytes (docs/CI.md).
  // Every host-side upload path is refused on every host; preflight, --dry-run and --qualify-only still run.
  if (rest[0] === "cargo" || rest[0] === "npm") {
    const uploads = rest[0] === "npm"
      ? rest.includes("--publish") || rest.includes("--local")
      : !rest.includes("--dry-run") && !rest.includes("--qualify-only");
    // Unconditional: a caller-set GITHUB_ACTIONS=true never lifts it (CI uploads use scripts/ci/publish.mjs and reviewed-candidate.mjs).
    if (uploads) {
      console.error(hostUploadRefusalMessage(`right-release publish ${rest[0]}`));
      process.exit(2);
    }
  }
  if ((rest[0] === "cargo" || rest[0] === "npm") && rest.includes("--local")) {
    run("local-publish.mjs", rest);
  } else if (rest[0] === "cargo") {
    run("publish-cargo.mjs", rest.slice(1));
  } else if (rest[0] === "npm") {
    run("publication-gate.mjs", rest.slice(1));
  } else if (rest[0] === "swift") {
    run("publish-swift.mjs", rest.slice(1));
  } else {
    run("upload-release.mjs", rest);
  }
} else if (first === "inventory") {
  if (args[1] !== "check") {
    console.error("right-release inventory: expected check");
    process.exit(2);
  }
  run("inventory-check.mjs", args.slice(2));
} else if (first === "model") {
  const rest = args.slice(1);
  if (rest[0] !== "promote") {
    console.error("right-release model: expected promote");
    process.exit(2);
  }
  run("model-promote.mjs", rest.slice(1));
} else if (first === "addon") {
  run("addon-command.mjs", args.slice(1));
} else if (first === "direct-release") {
  run("direct-release-command.mjs", args.slice(1));
} else if (first === "lsclean") {
  runBinary("bash", [path.join(packageRoot, "lsclean.sh"), ...args.slice(1)]);
} else if (first === "generate-dmg-background") {
  runBinary("python3", [path.join(packageRoot, "generate-dmg-background.py"), ...args.slice(1)]);
} else if (first === "build" && args.includes("--web")) {
  run("web-build.mjs", args.slice(1).filter((arg) => arg !== "--web"));
} else if (first === "license-notices" && (args[1] === "cargo" || args[1] === "binaries")) {
  // `license-notices npm` stays on the commands map; the Rust and native-binary appendices have their own modules.
  run(args[1] === "cargo" ? "cargo-license-notices.mjs" : "binary-license-notices.mjs", args.slice(2));
} else if (commands.has(first)) {
  run(commands.get(first), args.slice(1));
} else if (first.startsWith("-")) {
  run("build-release.mjs", args);
} else {
  console.error(`right-release: unknown command: ${first}\n`);
  printHelp();
  process.exit(2);
}

function run(script, scriptArgs, { cwd = process.cwd() } = {}) {
  const child = spawn(process.execPath, [path.join(packageRoot, script), ...scriptArgs], {
    cwd,
    env: process.env,
    stdio: "inherit",
    windowsHide: true,
  });
  child.on("error", (error) => {
    console.error(`right-release: failed to start ${script}: ${error.message}`);
    process.exit(1);
  });
  child.on("exit", (code) => process.exit(code ?? 1));
}

function runTest(testArgs, successMessage) {
  const child = spawn(process.execPath, testArgs, {
    cwd: process.cwd(),
    env: process.env,
    stdio: "inherit",
    windowsHide: true,
  });
  child.on("error", (error) => {
    console.error(`right-release: failed to start doctor --all: ${error.message}`);
    process.exit(1);
  });
  child.on("exit", (code) => {
    if (code === 0 && successMessage) console.log(successMessage);
    process.exit(code ?? 1);
  });
}

function runBinary(cmd, cmdArgs) {
  const child = spawn(cmd, cmdArgs, {
    cwd: process.cwd(),
    env: process.env,
    stdio: "inherit",
    windowsHide: true,
  });
  child.on("error", (error) => {
    console.error(`right-release: failed to start ${cmd}: ${error.message}`);
    process.exit(1);
  });
  child.on("exit", (code) => process.exit(code ?? 1));
}

function printHelp() {
  console.log(`right-release <command> [options]

Commands:
  pe digest <file> [--algorithm sha256|sha384|sha512] [--json] | pe imports <file> [--allow dll,...] [--allow-file <path>]  Signature-independent PE content digest; import-closure check
  icons ico|icns --out <file> --frame <PNG>... [--dir <folder>]  Pack hand-tuned per-size PNG frames into an ICO or ICNS
  init --name <Product Name> --id <reverse.dns.bundle.id> [--slug <lowercase>] [--dir <root>] [--dry-run]  Rename the desktop app template into a real app, in place
  stage-xcframework --crate <dir> --targets <triple,...> --headers <dir> --out <Name.xcframework>  Build a Rust staticlib crate through the broker and assemble an iOS xcframework
  install-channels --facts <facts.json> --out <dir> [--check]  Generate install.sh, install.ps1, the Homebrew cask and the winget manifests from the verified release facts
  linux-publish publish --app <slug> --out-dir <dir> --approve <manifest sha256> [--dry-run] | presign --app <slug> --version <v> --arch <x86_64|aarch64> [--expires <s>]  Private Linux R2 publication and one-artifact presigned URLs
  plugin-install --app <slug> --plugin-dir <installed plugin folder> [--version <v>] [--claude-root <dir>]...  Register the installed app's Claude plugin in every Claude config root and read the version back
  rustright-stage [--repo <rustright checkout>] [--scratch <dir>] [--cutover [--apply] [--config-next <file>]]  Stage the gate-compiled RustRight broker build (sign, stage, approve, write the cutover); rustright-install cutover only for the swap
  session-run [--state-dir <dir>] [--timeout-ms <n>] -- <command> [args...]  Windows: run one command in the signing user's interactive logon session (one-shot task, hidden)
  nsis-pack --script <installer.nsi> --payload <dir> --output <Setup.exe> [--define NAME=VALUE]...  Pack a signed multi-exe payload with makensis (signingContract windows-payload-authenticode-before-nsis-v1)
  nsis-template --from <Tauri stock installer.nsi> --out <template.nsi>  Derive the in-place-upgrade NSIS template the Windows release contract requires
  stage-sidecar [--config <file>] [--target <triple>] [--json]  Stage declarative sidecars into src-tauri/binaries (Tauri externalBin naming)
  assemble-app --platform mac|win [--profile release|dev] [--build] [--out <dir>] | --verify-staged [--signed] | --package  Assemble the declared composite app (assembly.<platform>) for production packaging; the same definition installs through dev
  recipe-build --plan <json> | --plan-file <path> [--app-root <dir>]  Run a package recipe: prepare steps, the Tauri build, postBuild steps (argv, no shell, fail closed)
  dmg build --app <.app> --out <dmg> --volname <name> [--background <png>] [--spec <appdmg.json>]
            [--icon-size N] [--app-position x,y] [--applications-position x,y] [--window w,h] [--window-position x,y]
            [--sign [--identifier <codesign-identifier>] [--receipt <path>]]
                                                      Build branded UDZO image without Finder; --sign then Developer ID signs the image (secure timestamp, no hardened runtime; never notarizes)
  install-app --dmg <path.dmg> [--app-name Pulse.app] [--bundle-id <id>] [--dest /Applications]
              [--relaunch|--no-relaunch] [--json]
                                                      Verify a signed DMG, quit, replace & relaunch hidden; no UI, no osascript (macOS)
                                                      A release install keeps the replaced app beside the fixed path as <App>.app.previous; --dev keeps NO old copy
  install-app --installer <Setup.exe> --dest <fixed install folder> --exe <App.exe> [--payload <file>]... [--payload-manifest <json>] [--json]
                                                      Windows: run the installer in place at the fixed folder; payload-only rollback (never the whole folder, user data beside the app is never copied)
  build [--platform mac|win] [--skip-checks] [--resume-from <phase>]
                                                      Resume macOS at prepackage, sign, package, post-sign, or harden
  build --web [--config <file>] [--dry-run]            Web frontend build only (config web.build steps); no Tauri, signing or packaging (alias: web-build)
  test [--config <file>] [--suite <name>[,<name>]]... [--runner <name>] [--list] [--json] [-- <args>]
                                                      Run the app's declared test suites (config tests.suites / tests.runners) in order; stops at the first failure
  license-notices npm [--config <file>] [--output <file>] [--product-name <name>] [--check]
                                                      Write the third-party npm license appendix HTML from pnpm licenses (config legal.npmNotices); --check only compares
  license-notices cargo [--config <file>] [--output <file>] [--check]
                                                      Write the third-party Cargo license appendix HTML through cargo about (config legal.cargoNotices); --check only compares
  license-notices binaries [--config <file>] [--output <file>] [--product-name <name>] [--receipt <path>] [--check]
                                                      Write the notices for shipped programs that are not Cargo or npm dependencies (config legal.binaryNotices); --check only compares
  toolchain swift --version <x.y.z> --sha256 <pin> [--url <https url>] [--github-env] [--json]
                                                      Windows: install the pinned swift.org Swift toolchain (sha256 verified before it runs), check swift --version, find the runtime bin; --github-env exports what the installer changed to GITHUB_ENV / GITHUB_PATH
  dev --platform win|mac [--config <path>] [--dry-run] [--build-only]
                                                      Incremental unsigned build & optional local install
  swift-package <windows-stage|msix|mac-app> --config <swift-package.json> [--dry-run] [--no-sign] [--sign] [--notarize] [--profile <name>]
                                                      Stage SwiftPM app; build+sign MSIX (Windows) or assemble+sign+notarize .app (macOS); never uploads
  bundle-scan [--allow-name <basename>]... <bundle-root>...
                                                      Fail when a bundle carries Node/Python runtimes or script sources
  dist-scan --dist <dir> --forbid <string>... [--forbid-file <path>] [--forbid-name <regex>]... [--ext js,css,...]
                                                      Fail when a built web dist/ carries a forbidden marker string or mock/fixture chunk name (dev, mock or fixture code in release)
  sign-dev-artifact --artifact <dir> --manifest <sign.json> [--metadata <payload.json>] [--evidence <path>] [--dry-run]
                                                      Developer ID sign an existing CI dev artifact per file with fixed identifiers; never builds, notarizes or publishes (macOS)
  sign-candidate --platform win|mac --artifact <dir> --candidate-receipt <receipt.json> --out <binding.json> [--manifest <sign.json>] [--publisher <subject>] [--dry-run]
                                                      Sign the exact unsigned candidate bytes (sha256 checked against the candidate receipt) instead of rebuilding; writes a candidate-sha -> signed-sha binding receipt
  engine-locate --engine cutright|genright [--sha256 <hex>] [--json]
                                                      Print the verified path of the installed CutRight/GenRight engine (fixed route, signature and identity checked, no override)
  identity-scan --target <path> [--identifier <id>] [--team <OU>] [--cdhash <hex>] [--arch <arch>]...
                                                      Assert codesign Identifier/Team/cdhash/lipo archs; reject ad-hoc
  upload --release <id> --platform mac|win --tier patch|update
                                                      Upload one sealed release; never builds
  upload --platform ios --release <id> [--apply]       Sealed IPA to TestFlight, then the exact build into the beta groups; dry run unless --apply (macOS)
  ios-credentials store --key-id <KEYID> --issuer <uuid> | check
                                                      Put the App Store Connect API key (stdin), key id and issuer into the login Keychain once, or check them; never a file (macOS)
  qa --stage installed --platform mac|win [--release <id>]   Run rightkit-qa (and the journeys lane when the config sets qa.journeys) and write the sealed QA receipt. Refused inside a QA run. The receipt must match the platform and release id, come from an approved runner digest, and show every release-critical journey passed
                                                      Admission is per app (installed = upload and publish; there is no source stage, GATE-CONTRACT GC-A07), in qa-admission-policy.json: warn (default) records a refusal and continues; refuse blocks the publication. Only adrian moves an app from refuse back to warn, or approves a runner
  qa audit [--app <dir>] [--json] [--since <YYYY-MM-DD>]            List installed QA status per release; exit 1 if an uploaded build lacks passing QA
  qa policy show | set --app <app> --mode warn|refuse --set-by <name> [--stage installed]
                                                      Show the QA admission policy, or set an app's mode (both stages, or one with --stage)
  qa policy approve-runner --runner <file> --version <v> --platform mac|win --set-by adrian [--note <text>]
                                                      Approve a rightkit-qa runner build for one platform: the file must report "rightkit-qa <v>" from --version and <v> must be the published version
  publish-update --release <id> --platform mac|win --tier patch|update
                                                      Upload sealed bytes to R2 & register RightApps
  release                                             Compatibility alias for build
  publish                                             Compatibility alias for upload
  check-release-dependencies [--platform mac|win|linux | --all-targets]  Check app-forbidden release crates
  publish-local cargo --crate rightkit-<name> --commit <sha> --compile-report <file>
                                                      Needs the unit-gate report of a green --to compile of that commit
                                                      (either host); packages and publishes --no-verify from the commit,
                                                      verifies the crates.io index checksum
  publish-local npm --package @rightkit/<name> --commit <sha>
                                                      Mac: Class A on the pushed commit, pack it, publish with the
                                                      Keychain token (npm-rightkit-publish), verify the registry shasum
  publish npm --package @rightkit/<name> [--dry-run]  Gate preflight for npm publish
  publish npm --package @rightkit/<name> --publish --tarball <gated.tgz>
                                                      Publish the gated tarball with the Keychain token
                                                      (npm-rightkit-publish) and verify registry bytes
  publish cargo --crate <name> [--dry-run]           Test, inspect, scan, and publish one crates.io package
  publish npm --package @rightkit/<name> --local     Mac-only local publish under the committed local-build grant
  publish cargo --crate <name> --local               (.rightkit-local-build.json), on the Mac or Windows: runs the unit's CI tests, packs,
                                                      writes darwin-only (Mac) or win32-only (Windows) evidence, then the same
                                                      publication gate and publisher; refuses without the grant
  publish cargo --crate <name> --local --qualify-only --bundle <new-dir> [--jobs <1-64>]
                                                      Verify on source host; export crate bytes & gate evidence without uploading
  publish cargo --crate <name> --from-evidence <gate.json>
                                                      Reuse exact HEAD/artifact proof on upload host; recheck archive hash & registry bytes
  qualify cargo --crates <a,b> [--hosts win,mac] [--id <id>] [--allow-ignored-units <a,b>] [--jobs <1-64>] [--concurrency <1-8>] [--out <dir>] [--no-release] [--with-ci]
                                                      Qualify the crates on BOTH native hosts through the RustRight broker (Dell: Windows, Mac: macOS over ssh), seal one packed
                                                      asset and one receipt per host, attach them to the prerelease candidate-<id> and print the candidate and approval entry.
                                                      Needs a clean checkout with HEAD on origin/main (the other host at the same HEAD). Never uploads to a registry.
                                                      --with-ci also dispatches publish.yml for the same commit when the hosts start and pins that run in the candidate as clean-room proof
                                                      (Linux-required units and runtime owners no local workload covers are planned only with --with-ci, and then need that run to succeed).
                                                      Any repository: owner/name from its origin remote; hosts, approvals file and promotion workflow from .rightkit-gate.json
  publish swift [--dry-run] [--evidence <file>] [--workspace <dir>]
                                                      Check main, a clean tree, and the publication evidence, then tag RightKitSwift at its VERSION on origin
  inventory check [--json] [--warn-only] [--md <file>] [--no-cache]
                                                      Registry, account, dependency, app & hygiene drift (public endpoints)
  model promote --authority <app-key> --config <file> [--dry-run]
                                                      Sign and promote one runtime/model artifact
  addon doctor|build|upload|adopt <options>           Manage a signed headless add-on
  provision-model [--config <file>] [--id <bundle>] [--dry-run]  Fetch each modelBundles entry's pinned files into its dest, verifying size and sha256 (resumable; nothing unpinned)
  direct-release finalize [--config <file>] [--output-dir <dir>] [--dry-run]  Zip, SLSA provenance and CycloneDX SBOM when the asset names none, signed release manifest, install.ps1 bootstrap, publication plan for a direct (non-store) release, from the config's directRelease block (checked; uploads nothing)
  apple profile renew [--config <file>] [--profile <file>] [--dry-run]
                                                      Renew macOS profile for current Keychain signer
  signing-agent install|uninstall|status              Manage invisible Aqua-session signing service
  check [--repo <dir>] [--config <file>] [--commit <rev> | --worktree] [--only <rule,...>] [--list] [--print-baseline] [--baseline <file>]
                                                      The offline app check, same as rightkit-gate check: committed files only, every finding in one run (exit 0 pass, 1 findings, 2 could not run).
                                                      Build, package, dev, test, web-build, swift-package, recipe-build, assemble-app, stage-sidecar, qa, upload, publish, publish-update, github, doctor,
                                                      sign-windows, sign-updater, sign-candidate, sign-dev-artifact, addon build and create-mac-updater run it first and start nothing when it is red; there is no flag that skips it.
                                                      Baseline: .rightkit/app-check-baseline.json (entries carry issue, added and sunset; the sunset is at most 90 days after added)
  doctor [--platform mac|win] [--gates] [--inspect] [--strict]
                                                      Inspect one app's release config the way the build would refuse it; --gates also runs the build's pre-build source gates
                                                      --inspect lists admission findings (newer RightKit versions) as information instead of refusing them
                                                      --strict makes a row that could not run on this host (NOT RUN) a blocking problem; without it NOT RUN is printed and does not fail
                                                      --admission is still accepted and does nothing (admission is the default); it cannot be combined with --inspect
  doctor --all                                       Verify all Right Suite app release contracts
  suite-doctor                                       Verify all local Right Suite repositories
  ownership [--app <dir>] [--json]                   Fail on app copies of RightKit-owned capabilities
  ownership --staged [--app <dir>] [--json]          Manual check: scan the staged index for block-tier findings (no git hook runs it)
  hooks install [--app <dir>]                        Alias of rightkit-gate install-hook: retires the pre-push gate and the pre-commit ownership hook an earlier release wrote; writes no git hook
  ownership enroll [--root] [--name <device>] [--root-fingerprint <sha256>] [--app <dir>]
                                                      Enroll one native key or create a signed-device request
  ownership approve-key <fingerprint|request.json>    Approve one pending device key from an active host
  ownership revoke-key <fingerprint>                  Revoke one active device key
  ownership trust-sync | trust-refresh               Retired: no check needs the host's protected trust refreshed (prints why)
  ownership trust-compare [--json]                   Print this host's protected-trust digest (Mac is the reference)
  ownership-approval                                 Retired no-op: exceptions are plain entries in the repo exceptions file, edited directly and reviewed through git
  ownership-report --workspace <dir> [--markdown <file>] [--json-out <file>]
                                                      Report cross-app ownership & pending requests
  ownership-mandatory [--workspace <dir>] [--app <name>]... [--amendment v2.1] [--enforce] [--json]
                                                      Check each app declares every Table 1 owner at its required version (report by default)
  adoption-evidence --manifest <published-release-manifest.json> [--packets <dir>] [--app <dir> [--adoption <file>] [--target <target>]] [--json]
                                                      Validate the handoff manifest (derived fields, AP set = frozen packets) and, with --app, an app's adoption record (lock pins, closure, receipts)
  cache status [--json]                              Inspect the shared local build cache
  cache prune [--dry-run|--apply] [--json]           Plan or apply safe shared-target pruning
  cache migrate --config <file> [--dry-run|--apply] [--json]
                                                      Move a same-volume legacy target without copying
  disk check [--json]                                Per-writer sizes vs caps and free-space floor (exit 3 on warning)
  disk sweep [--dry-run] [--days N] [--delete] [--json]
                                                      Move stale idle heavy data to the heavy volume (delete only with --delete)
  disk run [--auto|--light]                          self-check, then the full pass (check, sweep, purge, daily report); --light is the stat-only hourly pass (floors, temp-like writers, scratch; purges only below the agent volume's soft floor); --auto picks full once a day after 03:30, else light (the scheduled job)
  disk run-root <name> [--days N] [--json]           Lease a run directory under the scratch root (default 3 days): the sweep skips it until the lease ends
  disk run-root --release <name>                     End a run-root lease
  disk schedule install|uninstall|status             Hourly launchd job (Mac) / hidden Task Scheduler entry (Windows) running "disk run --auto", bound to the stable per-user copy; status fails when no full pass finished in 26 h
  deps --check|--audit|--update                      Shared dependency lane
  deps --cargo-lock --manifest <Cargo.toml> --pin <crate>=<version> [--pin <crate>=<version>]...
                                                      Refresh one workspace's Cargo.lock (cargo update -p <crate> --precise <version>, one request per pin): the broker in the primary checkout on Mac and Dell, plain cargo on Linux; never a build. Refuses, and restores the lock, if any other file changes
  update check|apply|gate|land|discard|run|schedule [--repo <path>]
                                                      Run the pinned @rightkit/outdated updater (right-update) that moves stale pins; reads .rightkit/update.json
  hardening <artifact...>                            Run the Right Suite hardening scan
  lsclean <AppName.app>                              Clear macOS LaunchServices duplicates
  generate-dmg-background <options>                 Generate the branded multi-resolution DMG background
  mirror-root-artifact --file <path> --package-root <dir>
  mirror-root-artifact --config <file> --platform mac|win [--package-root <dir>]
                                                      Persist artifact(s) in RIGHT_RELEASE_ARTIFACT_DIR (config form: targets.<platform>.mirror entries, optional pruneSuffix)
  github --release <id> --tier patch|update --platform mac|win [--config <file>] [--repo owner/repo] [--dry-run]
                                                      Same checks and publisher as upload (explicit tier, github-releases provider + configured repository)
  github --addon <config> --platform mac|win [--repo owner/repo] [--dry-run]
                                                      Attach a sealed headless add-on to an immutable GitHub Release

Direct flags are treated as: right-release build <flags>.
Build is tier-neutral. Upload requires an explicit tier. Dev builds are incremental and unsigned.`);
}
}
