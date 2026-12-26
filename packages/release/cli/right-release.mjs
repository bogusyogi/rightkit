#!/usr/bin/env node
import path from "node:path";
import { spawnReleaseWrapper } from "../release-child.mjs";
import { fileURLToPath } from "node:url";
import { assertReleaseExecutionAllowed } from "../execution-policy.mjs";
import { installSpawnLedger } from "../spawn-ledger.mjs";
import { hostUploadRefusalMessage } from "../host-upload-refusal.mjs";
import { DISPATCH_SCRIPTS } from "../command-table.mjs";
import { asksForHelp, classifyCommand, commandAdmission, conflictingFlags, desktopPublication, iosExistingBuild } from "../command-policy.mjs";
import { COMMAND_TABLE, POLICY_TIERS } from "../command-table.mjs";

import { armCompilerTripwire } from "../compiler-tripwire.mjs";
const packageRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
// Uploading and publishing an update start no compiler: the tripwire is armed for the script and everything it starts.
const SIGN_SIDE_SCRIPTS = new Set(["upload-release.mjs", "publish-update.mjs", "github-release.mjs", "linux-publish.mjs", "install-channels.mjs"]);
const commands = DISPATCH_SCRIPTS;

installSpawnLedger();
const args = process.argv.slice(2);
const first = args[0];
const WORKTREE_COMPILES = new Set(["stage-sidecar", "stage-xcframework"]);
const SPLIT_COMMANDS = new Set(["test", "stage-sidecar", "stage-xcframework", "web-build", "build", "build-app", "package", "release", "qa", "journeys-build", "windows-identity", "assemble-app", "create-mac-updater"]);
const MOBILE_UPLOAD = (argv) => argv.some((a, i) => (a === "--platform" && ["ios", "android"].includes(argv[i + 1])) || a === "--platform=ios" || a === "--platform=android");
async function requireGreenCheck() {
  const { guardCommand, checkedCommandOf, checkModeFor, appDirectory } = await import("../app-check.mjs");
  const { readSourceSplit, SOURCE_SPLIT_UNSUPPORTED } = await import("../source-split.mjs");
  let split = null;
  try { split = readSourceSplit(); } catch (error) { console.error(`right-release: ${error.code ?? "RK_SOURCE_SPLIT"}: ${error.message}; nothing was started`); process.exit(2); }
  if (split) {
    const key = checkedCommandOf(args) ?? (args[0]?.startsWith("-") ? "build" : null);
    if (checkModeFor(args) && !SPLIT_COMMANDS.has(key) && !(key === "upload" && MOBILE_UPLOAD(args))) {
      console.error(`right-release: ${SOURCE_SPLIT_UNSUPPORTED}: right-release ${key ?? args.join(" ")} cannot run from the snapshot of ${split.commit.slice(0, 12)} yet: it reads the checkout's clean HEAD (ownership evidence, source QA identity, the clean-source and dirty-input gates), and a dirty checkout or another commit must never reach it; nothing was started`);
      process.exit(2);
    }
    const refusedSplit = guardCommand({ args, source: { repo: split.checkout, commit: split.commit, snapshot: split.snapshot, tree: split.tree, commonDir: split.commonDir } });
    if (!refusedSplit) return;
    for (const line of refusedSplit.lines) console.error(line);
    process.exit(refusedSplit.exitCode);
  }
  void WORKTREE_COMPILES;
  const refused = guardCommand({ args });
  if (!refused) return;
  // doctor reports every finding in one pass: the app check's findings travel to doctor, which prints them with its own and fails once.
  if (first === "doctor" && refused.exitCode === 1) { process.env.RK_APP_CHECK_FINDINGS = JSON.stringify(refused.lines); return; }
  for (const line of refused.lines) console.error(line);
  process.exit(refused.exitCode);
}
// -v / --version is right-release's own only as the first word; asksForHelp says where a help word counts.
const helpOrVersion = asksForHelp(args) || first === "-v" || first === "--version";
// Only these scripts stop on -h / --help before acting. Help for any other command is the general help, printed here, and nothing is started.
const HELP_SCRIPTS = new Set(["apple-profile-create.mjs", "apple-profile-renew.mjs", "app-sync-command.mjs", "build-release.mjs", "deps.mjs", "github-release.mjs", "hardeningscan.mjs", "ios-credentials-command.mjs", "model-promote.mjs", "release.mjs", "ship-command.mjs", "swift-package-command.mjs", "upload-release.mjs"]);
// These two dispatch to another script than the command table names, and that one does not answer help.
const dispatchesElsewhere = (first === "publish" && ["cargo", "npm", "swift"].includes(args[1])) || (first === "build" && args.includes("--web"));
if (asksForHelp(args) && COMMAND_TABLE[first] && (dispatchesElsewhere || !HELP_SCRIPTS.has(COMMAND_TABLE[first][0]))) {
  printHelp();
  process.exit(0);
}
// Refuse ambiguous flags and unqualified uploads before the app check.
// Desktop publication, including a seal rehearsal, needs the selected gate result.
{
  const conflict = conflictingFlags(args);
  if (conflict) { console.error(`right-release: ${conflict}`); process.exit(2); }
  const verdict = classifyCommand(args);
  const dryRun = args.includes("--dry-run") || args.includes("--check") || args.includes("--qualify-only");
  if (!helpOrVersion && !dryRun && verdict.tier === POLICY_TIERS.hostRefusedLiveUpload) {
    if (first === "ship" || first === "upload" || first === "publish-update") console.error("right-release: use ship --no-upload, then upload --release <sealed-id> --platform mac|win --tier patch|update");
    else console.error(hostUploadRefusalMessage(`right-release ${args.slice(0, first === "addon" ? 2 : 1).join(" ")}`));
    process.exit(2);
  }
  const signHalf = verdict.tier === POLICY_TIERS.hostAdmitted && (first === "package" || (first === "qa" && !["audit", "policy", "runner"].includes(args[1])));
  if (!helpOrVersion && ((!dryRun && signHalf) || desktopPublication(args) || (iosExistingBuild(args) && args.includes("--apply")))) {
    const { spawnSync } = await import("node:child_process");
    const { readGateStored } = await import("../gate-release-admission.mjs");
    const { readSourceSplit } = await import("../source-split.mjs");
    const { appDirectory } = await import("../app-check.mjs");
    // The commit and repository are the ones the command will build: the source split when one is set, else the repository of --config / --app-root, never the caller's working directory.
    let split = null;
    try { split = readSourceSplit(); } catch (error) { console.error(`right-release: ${error.code ?? "RK_SOURCE_SPLIT"}: ${error.message}; nothing was started`); process.exit(2); }
    let repo; let commit;
    if (split) { repo = split.checkout; commit = split.commit; } else {
      const dir = appDirectory(args, process.cwd());
      const git = (...a) => spawnSync("git", a, { cwd: dir, encoding: "utf8", windowsHide: true });
      const top = git("rev-parse", "--show-toplevel");
      const head = git("rev-parse", "HEAD");
      commit = head.status === 0 ? head.stdout.trim() : null;
      repo = top.status === 0 ? top.stdout.trim() : dir;
    }
    const stored = readGateStored({ commit, to: "build", repo });
    const admitted = commandAdmission(args, { stored });
    if (!admitted.allowed) { console.error(`right-release ${first}: refused at entry: ${admitted.why}`); process.exit(2); }
    // Report the specific input before the generic dirty-checkout guard runs.
    if (first === "package" || desktopPublication(args)) {
      const { lockfileDigestsForBuild } = await import("../sealed-file-binding.mjs");
      try { lockfileDigestsForBuild({ repoRoot: repo, sourceRoot: split?.snapshot ?? repo, commit }); }
      catch (error) { console.error(`right-release ${first}: ${error.message}`); process.exit(2); }
    }
  }
}
if (!first || first === "-h" || first === "--help") {
  printHelp();
  process.exit(0);
}
if (first === "--version" || first === "-v") {
  run("release.mjs", ["--version"]);
}
const githubBuildCommands = new Set(["release", "build", "build-app", "package", "swift-package", "sign-windows", "sign-updater", "create-mac-updater", "cargo-target", "web-build", "test"]);

try {
  if (!helpOrVersion && (githubBuildCommands.has(first)
    || first?.startsWith("-")
    || (first === "addon" && args[1] === "build")
    || (first === "direct-release" && args[1] === "finalize")
    || (first === "dmg" && args[1] === "build")
    || first === "qualify"
    || (first === "publish" && ["cargo", "swift"].includes(args[1])))) {
    assertReleaseExecutionAllowed({ command: `right-release ${args.join(" ")}`.trim() });
  }
} catch (error) {
  console.error(`right-release: ${error.message}`);
  process.exit(125);
}

// R2.2 step 1: the rule runner and the step list the gate runs. They are the check itself, so no green check guards them.
if (first === "scan" || first === "steps" || first === "typecheck") {
  const { scanCommand, stepsCommand, typecheckCommand } = await import("../gate/scan-steps.mjs");
  process.exit(await ({ scan: scanCommand, steps: stepsCommand, typecheck: typecheckCommand })[first](args.slice(1)));
}

// The staleness check builds nothing and is itself a check, so no green check guards it.
if (!helpOrVersion && !(first === "stage-xcframework" && args.includes("--check"))) await requireGreenCheck();

if (first === "--version" || first === "-v") {
  // The version child above owns the exit; no other command runs beside it.
} else if (first === "doctor") {
  run("release.mjs", ["--doctor", ...args.slice(1)]);
} else if (first === "check") {
  const { appDirectory } = await import("../app-check.mjs");
  const { runCheck } = await import("../gate/check-args.mjs");
  // The same route as `rightkit-gate check`: one Class A at the door, for the app directory unless --repo names another.
  process.exit(await runCheck(args.slice(1), { cwd: process.cwd(), repo: appDirectory(args, process.cwd()) }));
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
  run("local-qualify.mjs", args.slice(1));
} else if (first === "publish-local") {
  if (args[1] === "cargo") run("publish-local-cargo.mjs", args.slice(2));
  else run("publish-local-npm.mjs", args.slice(1));
} else if (first === "publish") {
  const rest = args.slice(1);
  if (rest[0] === "cargo" || rest[0] === "npm") {
    const uploads = rest[0] === "npm"
      ? rest.includes("--publish") || rest.includes("--local")
      : !rest.includes("--dry-run") && !rest.includes("--qualify-only");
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
  if (rest[0] === "preflight") {
    run("model-delivery-preflight.mjs", rest.slice(1));
  } else if (rest[0] === "promote") {
    run("model-promote.mjs", rest.slice(1));
  } else {
    console.error("right-release model: expected promote or preflight");
    process.exit(2);
  }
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
} else if (first === "license-notices" && ["cargo", "binaries", "text"].includes(args[1])) {
  run({ cargo: "cargo-license-notices.mjs", binaries: "binary-license-notices.mjs", text: "third-party-text-notices.mjs" }[args[1]], args.slice(2));
} else if (first === "build-app") {
  // The build half: a gate step; build-release.mjs refuses it anywhere else and writes the unsigned app into $GATE_TARGET_DIR/app.
  run("build-release.mjs", ["--build-app", ...args.slice(1)]);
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
  if (SIGN_SIDE_SCRIPTS.has(script)) armCompilerTripwire();
  const child = spawnReleaseWrapper(process.execPath, [path.join(packageRoot, script), ...scriptArgs], {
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

function runBinary(cmd, cmdArgs) {
  const child = spawnReleaseWrapper(cmd, cmdArgs, {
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
  stage-xcframework --crate <dir> --targets <triple,...> [--headers <dir>] --out <Name.xcframework>  Build a Rust staticlib crate through the broker and assemble an iOS xcframework
  install-channels facts --config <release config> --host <origin> --download-host <origin> --mac-dmg <path> --out <facts.json>  Write the release facts from the app's configs and installers
  install-channels --facts <facts.json> --out <dir> [--check | --approve <manifest sha256>]  Generate (--approve uploads the scripts) install.sh, install.ps1, the Homebrew cask and the winget manifests from the verified release facts
  linux-publish publish --app <slug> --out-dir <dir> --approve <manifest sha256> [--dry-run] | presign --app <slug> --version <v> --arch <x86_64|aarch64> [--expires <s>]  Private Linux R2 publication and one-artifact presigned URLs
  plugin-install --app <slug> --plugin-dir <installed plugin folder> [--version <v>] [--claude-root <dir>]...  Register the installed app's Claude plugin in every Claude config root and read the version back
  rustright-stage [--repo <rustright checkout>] [--scratch <dir>] [--split-control-root] [--cutover [--apply] [--config-next <file>]]  Run RustRight's own stage script (xps-stage.ps1 / mac-local-stage.sh: gate-output proof, sign, stage, approve, write the cutover); with --cutover, run that cutover script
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
  build-app --platform mac|win                       The build half, and the only command that starts a compiler. A gate step (the gate derives it for a Tauri crate or a workspace marked release_app): refuses anywhere else.
                                                      Runs prepare, sidecar staging, the Tauri build, helper embedding and the universal lipo; signs nothing and reads no credential; writes the
                                                      unsigned app and unsigned-app.json (rightkit.unsigned-app/1) to $GATE_TARGET_DIR/app, which the gate stores
  package --platform mac|win [--skip-checks] [--resume-from <phase>]
                                                      The sign half (Mac and Windows). Never starts a compiler (PATH tripwire enforces it). Takes the unsigned app from "gate stored --to build" (exactly one
                                                      stored step holding app/unsigned-app.json; class A and tests pass), verifies every file against the gate's SHA-256 map, then signs, notarizes/bundles,
                                                      makes the updater archive and seals with a producer binding. Refuses inside a gate step.
  ship --platform mac|win [--tier patch|update] [--config <file>] [--dry-run] [--no-upload]
                                                      Single resumable release command: runs up-front doctor checks, then build, package, installed QA, and upload, skipping steps whose current-commit receipts already passed
  build [--platform mac|win] [--skip-checks] [--resume-from <phase>]
                                                      Resume macOS at prepackage, sign, package, post-sign, or harden
  build --web [--config <file>] [--dry-run]            Web frontend build only (config web.build steps); no Tauri, signing or packaging (alias: web-build)
  test [--config <file>] [--suite <name>[,<name>]]... [--runner <name>] [--list] [--json] [-- <args>]
                                                      Run the app's declared test suites (config tests.suites / tests.runners) in order; stops at the first failure
  license-notices npm [--config <file>] [--output <file>] [--product-name <name>] [--check]
                                                      Write the third-party npm license appendix HTML from pnpm licenses (config legal.npmNotices); --check only compares
  license-notices text [--config <file>] [--strict]    Write the plain-text notice of bundled components (config legal.textNotices)
  kill-processes --platform mac|win [--config <file>]
                                                      Stop running app processes by exact name (config stopProcesses) before a build
  runtime-stage prepare|binary <name> --platform mac|win [--config <file>]
                                                      Stage what a sidecar kind cannot (config runtimeStage)
  mac-bundle-verify (--app <bundle>|--updater <archive>) [--config <file>]
                                                      Check a macOS app or updater archive (config macBundleChecks)
  license-notices cargo [--config <file>] [--output <file>] [--check]
                                                      Write the third-party Cargo license appendix HTML through cargo about (config legal.cargoNotices); --check only compares
  license-notices binaries [--config <file>] [--output <file>] [--product-name <name>] [--receipt <path>] [--check]
                                                      Write the notices for shipped programs that are not Cargo or npm dependencies (config legal.binaryNotices); --check only compares
  toolchain swift --version <x.y.z> --sha256 <pin> [--url <https url>] [--github-env] [--json]
                                                      Windows: install the pinned swift.org Swift toolchain (sha256 verified before it runs), check swift --version, find the runtime bin; --github-env exports what the installer changed to GITHUB_ENV / GITHUB_PATH
  swift-package <windows-stage|msix|mac-app> --config <swift-package.json> [--dry-run] [--no-sign] [--sign] [--notarize] [--profile <name>]
                                                      Stage SwiftPM app; build+sign MSIX (Windows) or assemble+sign+notarize .app (macOS); never uploads
  bundle-scan [--allow-name <basename>]... <bundle-root>...
                                                      Fail when a bundle carries Node/Python runtimes or script sources
  dist-scan --dist <dir> --forbid <string>... [--forbid-file <path>] [--forbid-name <regex>]... [--ext js,css,...]
                                                      Fail when a built web dist/ carries a forbidden marker string or mock/fixture chunk name (dev, mock or fixture code in release)
  sign-mac-files --artifact <dir> --manifest <sign.json> [--metadata <payload.json>] [--evidence <path>] [--dry-run]
                                                      Developer ID sign already-qualified files in an artifact directory per file with fixed identifiers; never builds, notarizes or publishes (macOS)
  sign-candidate --platform win|mac --artifact <dir> --candidate-receipt <receipt.json> --out <binding.json> [--manifest <sign.json>] [--publisher <subject>] [--dry-run]
                                                      Sign the exact unsigned candidate bytes (sha256 checked against the candidate receipt) instead of rebuilding; writes a candidate-sha -> signed-sha binding receipt
  corresponding-source --manifest <rows.json> [--out <dir>] [--repo-root <dir>] [--component <name>]
                                                      Deterministic corresponding-source archive and manifest per shipped binary row; local snapshots only
  schema-check <schema.json> <instance.json>...       Validate JSON files against a JSON Schema (draft-07 subset)
  engine-locate --engine cutright|genright [--sha256 <hex>] [--json]
                                                      Print the verified path of the installed CutRight/GenRight engine (fixed route, signature and identity checked, no override)
  identity-scan --target <path> [--identifier <id>] [--team <OU>] [--cdhash <hex>] [--arch <arch>]...
                                                      Assert codesign Identifier/Team/cdhash/lipo archs; reject ad-hoc
  upload --release <id> --platform mac|win --tier patch|update
                                                      Upload one sealed release; never builds
  upload --platform ios --release <id> [--apply]       Sealed IPA to TestFlight, then the exact build into the beta groups; dry run unless --apply (macOS)
  upload --platform ios --marketing-version <v> --build-number <n> [--internal-only|--make-internal-only] [--apply]  Groups of a build already in App Store Connect
  ios-credentials store --key-id <KEYID> --issuer <uuid> | check
                                                      Put the App Store Connect API key (stdin), key id and issuer into the login Keychain once, or check them; never a file (macOS)
  steps --qualification-plan --host <os> [--root <repo>] [--verify <file>]   Generate or verify source-bound gate and installed-QA obligations
  qa --stage installed --platform mac|win --release <id> [--qualification-plan <file>]   Run rightkit-qa (and the journeys lane when the config sets qa.journeys) and write the sealed QA receipt. Refused inside a QA run. The receipt must match the platform and release id, come from an approved runner digest, and show every release-critical journey passed
                                                      Admission is per app (installed = upload and publish; there is no source stage, GATE-CONTRACT GC-A07), in qa-admission-policy.json: a missing or invalid installed PASS is reported by publish-update, upload and github, and publication goes on (QA informs and never blocks publication).
  journeys-build [--manifest <journeys.toml>] --id <journey id>...   The gate's derived step (gate v0.6.7+; never written in an app .gate.toml): build the named adapter journeys (manifest build argv without rustright) and keep each listing + executables under $CARGO_TARGET_DIR/journeys/<id> for right-release qa
  windows-identity [--config <file>] [--dry-run] [--json]   Recipe prepare row (Windows): build, stamp and sign the identity MSIX the release config declares in windows.identity
  qa audit [--app <dir>] [--json] [--since <YYYY-MM-DD>]            List installed QA status per release; exit 1 if an uploaded build lacks passing QA
  qa policy show | set --app <app> --mode warn|refuse --set-by <name> [--stage installed]
                                                      Show the QA admission policy, or set an app's mode (both stages, or one with --stage)
  qa policy approve-runner --host --runner <file> --version <v> --platform mac|win --sha256 <reviewed-digest> [--note <text>]
                                                      Approve one reviewed runner locally with native owner authentication. The version must match the published or staged feed.
  admit-seal [--repo <dir>] [--commit <sha>] [--to compile|package]  After the gate build/package run passed: write gateAdmission into its sealed release (supports split producer/final signed seals)
  publish-update --release <id> --platform mac|win --tier patch|update
                                                      Upload sealed bytes to R2 & register RightApps
  release                                             Compatibility alias for build
  publish                                             Compatibility alias for upload
  check-release-dependencies [--platform mac|win|linux | --all-targets]  Check app-forbidden release crates
  publish-local cargo --crate rightkit-<name> --commit <sha>
                                                      Needs the gate's passing build of that crate at that commit
                                                      (gate build . --commit <sha> --workspace <crate>, either host);
                                                      packages and publishes --no-verify from the commit, verifies the
                                                      crates.io index checksum
  publish-local npm --package @rightkit/<name> --commit <sha> [--tag <dist-tag>]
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
  model preflight <r2|worker> [--config <file>]       Read-only proof of the pinned model objects and the model Worker (config modelDelivery)
  addon doctor|build|upload|adopt <options>           Manage a signed headless add-on
  provision-model [--config <file>] [--id <bundle>] [--dry-run]  Fetch each modelBundles entry's pinned files into its dest, verifying size and sha256 (resumable; nothing unpinned)
  direct-release finalize [--config <file>] [--output-dir <dir>] [--dry-run]  Archive (.zip for Windows, .tar.gz for macOS/Linux), SLSA provenance and CycloneDX SBOM, signed release manifest, install.ps1/install.sh bootstraps (with optional postSwapArgs), and publication plans (checked; uploads nothing)
  apple profile renew [--config <file>] [--profile <file>] [--dry-run]
                                                      Renew macOS profile for current Keychain signer
  signing-agent install|uninstall|status              Manage invisible Aqua-session signing service
  check --workspace <id>... [--repo <dir>] [--config <file>] [--commit <rev>] | check --list
                                                      The gate's preflight of the named workspaces, same as rightkit-gate preflight (exit 0 pass, 1 findings, 2 could not run). The app rules alone, in seconds: right-release scan app-rules.
                                                      Build, package, test, web-build, swift-package, recipe-build, assemble-app, stage-sidecar, qa, upload, publish, publish-update, github, doctor,
                                                      sign-windows, sign-updater, sign-candidate, sign-mac-files, addon build and create-mac-updater run it first and start nothing when it is red; there is no flag that skips it.
                                                      Baseline: .rightkit/app-check-baseline.json (entries carry issue, added and sunset; the sunset is at most 90 days after added)
  doctor [--platform mac|win] [--gates] [--inspect] [--strict]
                                                      Inspect one app's release config the way the build would refuse it; --gates also runs the build's pre-build source gates
                                                      --inspect lists admission findings (newer RightKit versions) as information instead of refusing them
                                                      --strict makes a row that could not run on this host (NOT RUN) a blocking problem; without it NOT RUN is printed and does not fail
                                                      --admission is still accepted and does nothing (admission is the default); it cannot be combined with --inspect
  ownership [--app <dir>] [--json]                   Fail on app copies of RightKit-owned capabilities
  ownership --staged [--app <dir>] [--json]          Manual check: scan the staged index for block-tier findings (no git hook runs it)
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
Build is tier-neutral. Upload requires an explicit tier. There is one build (GATE-CONTRACT GC-A15).`);
}
