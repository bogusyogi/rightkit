import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { assertNoForbiddenBuildFeatures, buildFeatureIssues } from "./qa-build-features.mjs";
import { expandRecipeBuildCommands } from "./recipe-build.mjs";
import { commandTokens } from "./release-switch-scan.mjs";
import { DEFAULT_WIN_TIMEOUT_MS, expandMacPackageTarget, expandPackageRecipeTarget, expandWinPackageTarget, PackageRecipeTargetError } from "./package-recipe-targets.mjs";
import { parseStageSidecarArgs } from "./stage-sidecar-command.mjs";
import { packageCommandOptional } from "./project-type.mjs";
import { swiftMacDmgPlan } from "./swift-mac-dmg.mjs";
import { tempRoot } from "./test-support/temp-roots.mjs";

const appRoot = path.resolve("fixture-app");
const NSIS = "windows-raw-exe-authenticode-before-nsis-v1";
const winTarget = (extra = {}) => ({
  signed: true,
  winPackage: { installer: "nsis", productName: "Demo", updater: true },
  sign: { prePackageFiles: ["src-tauri/target/x86_64-pc-windows-msvc/release/demo.exe"], files: ["src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/Demo_1.0.0_x64-setup.exe"] },
  ...extra,
});

test("winPackage expands to the two-phase NSIS hooks release.mjs already gates", () => {
  const out = expandWinPackageTarget(winTarget(), { appRoot, config: { packageManager: "pnpm" } });
  assert.equal(out.winPackage, undefined);
  assert.equal(out.signingContract, NSIS);
  // The build always runs through recipe-build now: stale cleanup first, the stability poll right after the build.
  const plan = planOf(out.prePackage);
  assert.deepEqual(plan.steps.map((step) => step.phase), ["build"]);
  assert.deepEqual(plan.steps[0].args.slice(0, 4), ["exec", "tauri", "build", "--no-bundle"]);
  assert.deepEqual(plan.cleanup, { remove: ["src-tauri/target/x86_64-pc-windows-msvc/release/demo.exe", "src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/Demo_1.0.0_x64-setup.exe"] });
  assert.deepEqual(plan.stability, { files: ["src-tauri/target/x86_64-pc-windows-msvc/release/demo.exe"] });
  assert.equal(out.prePackage.timeoutMs, DEFAULT_WIN_TIMEOUT_MS);
  assert.equal(out.package.timeoutMs, DEFAULT_WIN_TIMEOUT_MS);
  assert.deepEqual(out.package.args.slice(0, 5), ["exec", "tauri", "bundle", "--bundles", "nsis"]);
  assert.equal(JSON.parse(out.package.args.at(-1)).bundle.createUpdaterArtifacts, false);
  assert.equal(out.prePackage.env.TAURI_SIGNING_PRIVATE_KEY, "");
  assert.deepEqual(out.sign.prePackageFiles, ["src-tauri/target/x86_64-pc-windows-msvc/release/demo.exe"]);
  assert.equal(out.sign.files.length, 1);
});

test("winPackage refuses a hook script, sidecars and another signing contract", () => {
  const cfg = { appRoot, config: {} };
  assert.throws(() => expandWinPackageTarget(winTarget({ prePackage: { cmd: "node" } }), cfg), PackageRecipeTargetError);
  assert.throws(() => expandWinPackageTarget(winTarget({ package: { cmd: "node" } }), cfg), PackageRecipeTargetError);
  assert.throws(() => expandWinPackageTarget(winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, sidecars: ["a.exe"] } }), cfg), /externalBin/);
  assert.throws(() => expandWinPackageTarget(winTarget({ signingContract: "windows-msix-signed-v1" }), cfg), /signingContract/);
  assert.throws(() => expandWinPackageTarget(winTarget({ winPackage: { installer: "nsis", productName: "Demo" } }), cfg), /updater/);
});

const macTarget = (extra = {}) => ({
  signed: true,
  macPackage: {},
  notarize: { app: "src-tauri/target/universal-apple-darwin/release/bundle/macos/Demo.app", file: "dist/Demo_universal.dmg", profile: "apple-dev-notary" },
  ...extra,
});

test("macPackage expands to a universal app build, app-first notarization and right-release's own DMG", () => {
  const out = expandMacPackageTarget(macTarget(), { appRoot });
  assert.equal(out.macPackage, undefined);
  assert.ok(out.prePackage.args.includes("universal-apple-darwin"));
  assert.ok(out.prePackage.args.includes("--no-sign"));
  assert.deepEqual(out.sign.prePackageFiles, [out.notarize.app]);
  assert.equal(out.notarize.appBeforePackage, true);
  assert.equal(out.package, undefined);
  assert.equal(packageCommandOptional(out, "tauri", { expanded: true }), true);
  assert.equal(packageCommandOptional(out, "tauri"), false, "raw config must not authorize an injected recipe marker");
  const plan = swiftMacDmgPlan({ target: out, projectType: "tauri", appName: "Demo", resolve: (p) => p });
  assert.equal(plan.app, out.notarize.app);
  assert.equal(plan.out, "dist/Demo_universal.dmg");
  // A plain Tauri target with no recipe still builds its own DMG.
  assert.equal(swiftMacDmgPlan({ target: { notarize: { appBeforePackage: true, app: "a.app", file: "a.dmg" } }, projectType: "tauri" }), null);
});

test("macPackage refuses hooks, a non-DMG notarize file, dmg: false and unknown keys", () => {
  assert.throws(() => expandMacPackageTarget(macTarget({ prePackage: { cmd: "node" } }), { appRoot }), PackageRecipeTargetError);
  assert.throws(() => expandMacPackageTarget(macTarget({ notarize: { app: "a/Demo.app", file: "a.zip" } }), { appRoot }), /\.dmg/);
  assert.throws(() => expandMacPackageTarget(macTarget({ dmg: false }), { appRoot }), /dmg: false/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { lipo: true } }), { appRoot }), /unknown key/);
  assert.throws(() => expandMacPackageTarget(macTarget({ sign: { prePackageFiles: ["other.app"] } }), { appRoot }), /must include notarize.app/);
});

test("targets without a recipe pass through, and recipes are refused off their platform", () => {
  const plain = { signed: true, package: { cmd: "node" } };
  assert.equal(expandPackageRecipeTarget(plain, { platform: "win", appRoot, config: {} }), plain);
  assert.equal(expandPackageRecipeTarget(undefined, { platform: "mac", appRoot, config: {} }), undefined);
  assert.throws(() => expandPackageRecipeTarget({ macPackage: {} }, { platform: "android", appRoot, config: {} }), PackageRecipeTargetError);
  const injected = expandPackageRecipeTarget({ signed: true, recipe: { kind: "macPackage" } }, { platform: "mac", appRoot, config: {} });
  assert.equal(injected.recipe, undefined);
  assert.equal(packageCommandOptional(injected, "tauri", { expanded: true }), false);
  assert.equal(packageCommandOptional({ winPackage: {} }, "tauri"), true);
  assert.equal(packageCommandOptional({}, "tauri"), false);
});

test("stage-sidecar defaults to right-release.config.json when the app directory has it, else the legacy module", () => {
  const app = tempRoot("stage-sidecar-config-");
  assert.equal(parseStageSidecarArgs([], app).config, "right-release.config.mjs");
  writeFileSync(path.join(app, "right-release.config.json"), JSON.stringify({ schema: 1, app: "demo" }));
  assert.equal(parseStageSidecarArgs([], app).config, "right-release.config.json");
  assert.equal(parseStageSidecarArgs(["--config", "other.mjs"], app).config, "other.mjs");
});

test("stage-sidecar CLI arguments", () => {
  assert.deepEqual(parseStageSidecarArgs(["--target", "aarch64-apple-darwin", "--json"]), { config: "right-release.config.mjs", target: "aarch64-apple-darwin", json: true, check: false, ifStale: false, prebuildOnly: false });
  assert.equal(parseStageSidecarArgs(["--target", "universal-apple-darwin", "--if-stale"]).ifStale, true, "only a Mac package recipe's prepare step asks for the no-op");
  assert.throws(() => parseStageSidecarArgs(["--target"]), /needs a value/);
  assert.throws(() => parseStageSidecarArgs(["--bogus"]), /unknown/);
});

// ---- profile, tauriConfig, prepare and postBuild (bogusyogi/rightkit#345) ----

const planOf = (command) => {
  assert.equal(command.cmd, process.execPath);
  assert.ok(path.isAbsolute(command.args[0]) && command.args[0].endsWith("recipe-build.mjs"));
  assert.equal(command.args[1], "--plan");
  return JSON.parse(command.args[2]);
};

test("winPackage profile and tauriConfig reach both Tauri phases; prepare wraps prePackage in recipe-build", () => {
  const direct = expandWinPackageTarget(winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, profile: "release-iterate", tauriConfig: "src-tauri/tauri.bundle.json" } }), { appRoot, config: {} });
  assert.deepEqual(planOf(direct.prePackage).steps[0].args.slice(-6), ["--config", "src-tauri/tauri.bundle.json", "--", "--profile", "release-iterate", "--locked"]);
  assert.equal(direct.package.args.includes("--profile"), false, "tauri bundle runs no Cargo and refuses the Cargo profile");
  assert.ok(direct.package.args.includes("src-tauri/tauri.bundle.json"));
  assert.equal(JSON.parse(direct.package.args.at(-1)).bundle.createUpdaterArtifacts, false);
  assert.equal(direct.winPackage, undefined);

  const prepare = [{ cmd: "node", args: ["scripts/stage-ffmpeg.mjs"] }, { cmd: "right-release", args: ["stage-sidecar"], cwd: "." }];
  const wrapped = expandWinPackageTarget(winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, prepare } }), { appRoot, config: {} });
  const steps = planOf(wrapped.prePackage).steps;
  assert.deepEqual(steps.map((step) => step.phase), ["prepare", "prepare", "build"]);
  assert.deepEqual(steps[0], { phase: "prepare", cmd: "node", args: ["scripts/stage-ffmpeg.mjs"] });
  assert.deepEqual(steps[2].args.slice(0, 4), ["exec", "tauri", "build", "--no-bundle"]);
  assert.equal(wrapped.prePackage.env.TAURI_SIGNING_PRIVATE_KEY, "");
  assert.equal(wrapped.package.cmd, "pnpm");
});

test("winPackage refuses postBuild, absolute or escaping paths, bad profiles and malformed commands", () => {
  const cfg = { appRoot, config: {} };
  const withSpec = (extra) => winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, ...extra } });
  assert.throws(() => expandWinPackageTarget(withSpec({ postBuild: [{ cmd: "x" }] }), cfg), /postBuild is not supported/);
  assert.throws(() => expandWinPackageTarget(withSpec({ tauriConfig: "../x.json" }), cfg), /stay inside the app/);
  assert.throws(() => expandWinPackageTarget(withSpec({ tauriConfig: "cfg.toml" }), cfg), /\.json/);
  assert.throws(() => expandWinPackageTarget(withSpec({ profile: "Release Fast" }), cfg), /Cargo profile/);
  assert.throws(() => expandWinPackageTarget(withSpec({ prepare: "node x" }), cfg), /array/);
  assert.throws(() => expandWinPackageTarget(withSpec({ prepare: [{ cmd: "node", shell: true }] }), cfg), /unknown key/);
  assert.throws(() => expandWinPackageTarget(withSpec({ prepare: [{ cmd: "node", args: [1] }] }), cfg), /list of strings/);
  assert.throws(() => expandWinPackageTarget(withSpec({ prepare: [{ cmd: "node", cwd: "/abs" }] }), cfg), /stay inside the app/);
});

test("macPackage profile, tauriConfig, prepare and postBuild run in order through one prePackage command", () => {
  const out = expandMacPackageTarget(macTarget({ macPackage: {
    profile: "release-iterate", tauriConfig: "src-tauri/tauri.mac.json", features: ["qa"],
    prepare: [{ cmd: "node", args: ["scripts/stage-pdfium.mjs"] }],
    postBuild: [{ cmd: "ditto", args: ["--noqtn", "libpdfium.dylib", "Demo.app/Contents/Frameworks/libpdfium.dylib"] }],
  } }), { appRoot });
  const steps = planOf(out.prePackage).steps;
  assert.deepEqual(steps.map((step) => step.phase), ["prepare", "build", "postBuild"]);
  const build = steps[1].args;
  assert.deepEqual(build.slice(-4), ["--", "--profile", "release-iterate", "--locked"]);
  assert.ok(build.includes("--no-sign") && build.includes("universal-apple-darwin"));
  assert.equal(build[build.indexOf("--config") + 1], "src-tauri/tauri.mac.json");
  assert.ok(build.indexOf("--features") < build.indexOf("--"), "Cargo flags go after --, Tauri flags before");
  assert.deepEqual(steps[2], { phase: "postBuild", cmd: "ditto", args: ["--noqtn", "libpdfium.dylib", "Demo.app/Contents/Frameworks/libpdfium.dylib"] });
  assert.deepEqual(out.sign.prePackageFiles, [out.notarize.app]);
  assert.equal(out.notarize.appBeforePackage, true);
  // Without prepare/postBuild the direct Tauri command is kept, now with the profile.
  const plain = expandMacPackageTarget(macTarget({ macPackage: { profile: "release-iterate" } }), { appRoot });
  assert.equal(plain.prePackage.cmd, "pnpm");
  assert.deepEqual(plain.prePackage.args.slice(-4), ["--", "--profile", "release-iterate", "--locked"]);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { postBuild: [{ args: [] }] } }), { appRoot }), /cmd must be/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { profile: "X" } }), { appRoot }), /Cargo profile/);
});

// ---- triple, cleanup, jobs, timeout, cleanStale, managed target roots (bogusyogi/rightkit#345 gap reports) ----

test("macPackage triple overrides universal; universal false is this host's arch", () => {
  const app = "src-tauri/target/aarch64-apple-darwin/release/bundle/macos/Demo.app";
  const out = expandMacPackageTarget(macTarget({ macPackage: { triple: "aarch64-apple-darwin", universal: true }, notarize: { app, file: "dist/Demo_arm64.dmg" } }), { appRoot, env: {} });
  assert.equal(out.prePackage.args[out.prePackage.args.indexOf("--target") + 1], "aarch64-apple-darwin");
  assert.equal(out.recipe.universal, false);
  const host = expandMacPackageTarget(macTarget({ macPackage: { universal: false } }), { appRoot, env: {} });
  assert.equal(host.prePackage.args[host.prePackage.args.indexOf("--target") + 1], process.arch === "arm64" ? "aarch64-apple-darwin" : "x86_64-apple-darwin");
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { triple: "universal-apple-darwin" } }), { appRoot, env: {} }), /triple must be one of/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { triple: "x86_64-apple-darwin" } }), { appRoot, env: {} }), /notarize.app is under universal-apple-darwin/);
});

test("macPackage cleanup becomes built-in recipe-build cleanup, not an app script", () => {
  const out = expandMacPackageTarget(macTarget({ dmg: { volname: "Demo Installer" }, macPackage: { cleanup: { staleApps: true, staleDmgVolumes: true, lsclean: true } } }), { appRoot, env: {} });
  const plan = planOf(out.prePackage);
  assert.deepEqual(plan.steps.map((step) => step.phase), ["build"]);
  assert.deepEqual(plan.cleanup, { dmgVolumes: ["Demo", "Demo Installer"], apps: { dir: "src-tauri/target/universal-apple-darwin/release/bundle/macos", remove: true, unregister: true } });
  const lsOnly = planOf(expandMacPackageTarget(macTarget({ macPackage: { cleanup: { lsclean: true } } }), { appRoot, env: {} }).prePackage);
  assert.deepEqual(lsOnly.cleanup.apps, { dir: "src-tauri/target/universal-apple-darwin/release/bundle/macos", remove: false, unregister: true });
  assert.equal(lsOnly.cleanup.dmgVolumes, undefined);
  assert.equal(expandMacPackageTarget(macTarget({ macPackage: { cleanup: {} } }), { appRoot, env: {} }).prePackage.cmd, "pnpm");
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { cleanup: { shell: true } } }), { appRoot, env: {} }), /unknown key/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { cleanup: { lsclean: "yes" } } }), { appRoot, env: {} }), /must be a boolean/);
});

test("winPackage jobs, timeoutMs and cleanStale", () => {
  const spec = (extra) => winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, ...extra } });
  const cfg = { appRoot, config: {}, env: {} };
  const out = expandWinPackageTarget(spec({ jobs: 4, profile: "release-iterate", timeoutMs: 600000, cleanStale: false }), cfg);
  const plan = planOf(out.prePackage);
  assert.deepEqual(plan.steps[0].args.slice(-6), ["--", "--profile", "release-iterate", "--jobs", "4", "--locked"]);
  assert.equal(plan.cleanup, undefined);
  assert.deepEqual(plan.stability.files, out.sign.prePackageFiles);
  assert.equal(out.prePackage.timeoutMs, 600000);
  assert.equal(out.package.timeoutMs, 600000);
  assert.deepEqual(planOf(expandWinPackageTarget(spec({ jobs: 2 }), cfg).prePackage).steps[0].args.slice(-4), ["--", "--jobs", "2", "--locked"]);
  assert.throws(() => expandWinPackageTarget(spec({ jobs: 0 }), cfg), /jobs must be a positive integer/);
  assert.throws(() => expandWinPackageTarget(spec({ jobs: 1.5 }), cfg), /jobs/);
  assert.throws(() => expandWinPackageTarget(spec({ timeoutMs: -1 }), cfg), /timeoutMs/);
  assert.throws(() => expandWinPackageTarget(spec({ cleanStale: "yes" }), cfg), /cleanStale must be a boolean/);
});

test("managed Cargo target roots: declared paths follow cargo metadata when requested or CARGO_TARGET_DIR is set", () => {
  const managed = path.join(appRoot, ".cargo-target");
  const asked = [];
  const resolveTargetRoot = (manifest) => { asked.push(manifest); return managed; };
  const win = expandWinPackageTarget(winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, cargoTargetRoot: true } }), { appRoot, config: {}, env: {}, resolveTargetRoot });
  assert.deepEqual(asked, [path.join(appRoot, "src-tauri", "Cargo.toml")]);
  assert.deepEqual(win.sign.prePackageFiles, [".cargo-target/x86_64-pc-windows-msvc/release/demo.exe"]);
  assert.deepEqual(win.sign.files, [".cargo-target/x86_64-pc-windows-msvc/release/bundle/nsis/Demo_1.0.0_x64-setup.exe"]);
  assert.deepEqual(planOf(win.prePackage).stability.files, win.sign.prePackageFiles);
  assert.equal(win.winPackage, undefined);

  // An explicit Cargo.toml path; the mac app, signing set and bundle dir move together. (CARGO_TARGET_DIR alone triggers the
  // same lookup only when <tauriCwd>/src-tauri/Cargo.toml exists, which the fixture app does not have.)
  const mac = expandMacPackageTarget(macTarget({ macPackage: { cargoTargetRoot: "src-tauri/Cargo.toml", cleanup: { staleApps: true } } }), { appRoot, env: { CARGO_TARGET_DIR: managed }, resolveTargetRoot });
  assert.equal(mac.notarize.app, ".cargo-target/universal-apple-darwin/release/bundle/macos/Demo.app");
  assert.deepEqual(mac.sign.prePackageFiles, [mac.notarize.app]);
  assert.equal(planOf(mac.prePackage).cleanup.apps.dir, ".cargo-target/universal-apple-darwin/release/bundle/macos");

  // Not requested and no env: untouched and cargo is never asked. A path outside the default prefix is left alone.
  asked.length = 0;
  assert.equal(expandWinPackageTarget(winTarget(), { appRoot, config: {}, env: {}, resolveTargetRoot }).sign.prePackageFiles[0], "src-tauri/target/x86_64-pc-windows-msvc/release/demo.exe");
  assert.deepEqual(asked, []);
  const custom = expandWinPackageTarget(winTarget({ sign: { prePackageFiles: ["out/demo.exe"], files: ["out/setup.exe"] }, winPackage: { installer: "nsis", productName: "Demo", updater: true, cargoTargetRoot: true } }), { appRoot, config: {}, env: {}, resolveTargetRoot });
  assert.deepEqual(custom.sign.prePackageFiles, ["out/demo.exe"]);

  // A target directory outside the app cannot be addressed by app-relative paths: fail closed. A resolver failure too.
  const outside = () => path.resolve(appRoot, "..", "elsewhere");
  assert.throws(() => expandWinPackageTarget(winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, cargoTargetRoot: true } }), { appRoot, config: {}, env: {}, resolveTargetRoot: outside }), /outside the app/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { cargoTargetRoot: true } }), { appRoot, env: {}, resolveTargetRoot: () => { throw new Error("no cargo"); } }), /cannot resolve the Cargo target directory/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { cargoTargetRoot: 5 } }), { appRoot, env: {}, resolveTargetRoot }), /cargoTargetRoot/);
});

test("F1: a recipe-build wrapped macPackage with features [qa-native] is refused by the forbidden-feature scan exactly as an unwrapped one", () => {
  const wrapped = expandMacPackageTarget(macTarget({ macPackage: { features: ["qa-native"], cleanup: { staleApps: true } } }), { appRoot, env: {} });
  const plain = expandMacPackageTarget(macTarget({ macPackage: { features: ["qa-native"] } }), { appRoot, env: {} });
  assert.equal(plain.prePackage.cmd, "pnpm");
  assert.match(wrapped.prePackage.args[1], /--plan/);
  const scan = (prePackage) => buildFeatureIssues({ root: appRoot, commands: [{ label: "target.prePackage", command: prePackage }] }).filter((issue) => issue.includes("qa-native"));
  assert.ok(scan(plain.prePackage).length > 0, "the unwrapped command is refused");
  assert.ok(scan(wrapped.prePackage).length > 0, "the wrapped command is refused too");
  assert.throws(() => assertNoForbiddenBuildFeatures({ root: appRoot, commands: [{ label: "target.prePackage", command: wrapped.prePackage }] }), /qa-native/);
  // The closure and token scan inputs carry every step, so `--features qa-native` is a plain token pair there.
  const commands = expandRecipeBuildCommands(wrapped.prePackage, { root: appRoot });
  assert.ok(commands.length >= 2);
  const featureIndex = commandTokens(commands.at(-1)).indexOf("--features");
  assert.ok(featureIndex >= 0 && commandTokens(commands.at(-1))[featureIndex + 1] === "qa-native");
});

test("F1: prepare and postBuild steps and --plan-file plans are scanned, and an unreadable plan fails closed", () => {
  const prePackage = { cmd: process.execPath, args: ["/x/recipe-build.mjs", "--plan", JSON.stringify({ version: 1, steps: [{ phase: "prepare", cmd: "cargo", args: ["build", "-F", "dev-native"] }, { phase: "build", cmd: "pnpm", args: ["exec", "tauri", "build"] }, { phase: "postBuild", cmd: "cargo", args: ["run", "--all-features"] }] })] };
  const found = buildFeatureIssues({ root: appRoot, commands: [{ label: "target.prePackage", command: prePackage }] });
  assert.ok(found.some((issue) => issue.includes("dev-native")));
  assert.ok(found.some((issue) => issue.includes("--all-features")));
  const planFile = { cmd: "node", args: ["recipe-build.mjs", "--plan-file", "plan.json"] };
  const readFile = () => JSON.stringify({ version: 1, steps: [{ phase: "build", cmd: "cargo", args: ["build", "--features=qa-control"] }] });
  assert.equal(expandRecipeBuildCommands(planFile, { root: appRoot, readFile }).length, 2);
  assert.throws(() => expandRecipeBuildCommands(planFile, { root: appRoot, readFile: () => { throw new Error("ENOENT"); } }), { code: "RECIPE_BUILD_PLAN_INVALID" });
  assert.throws(() => expandRecipeBuildCommands({ cmd: "node", args: ["recipe-build.mjs", "--plan", "{not json"] }), { code: "RECIPE_BUILD_PLAN_INVALID" });
  assert.deepEqual(expandRecipeBuildCommands({ cmd: "pnpm", args: ["tauri", "build"] }), [{ cmd: "pnpm", args: ["tauri", "build"] }]);
});

test("macPackage updater emits create-mac-updater first in postSign, from the signed app", () => {
  const out = expandMacPackageTarget(macTarget({ macPackage: { updater: true } }), { appRoot });
  assert.equal(out.postSign.length, 1);
  assert.equal(out.postSign[0].cmd, process.execPath);
  assert.match(out.postSign[0].args[0], /create-mac-updater\.mjs$/);
  assert.deepEqual(out.postSign[0].args.slice(1), ["--app", out.notarize.app, "--output", "Demo.app.tar.gz"]);
  // An explicit output, and an app-declared postSign (single command or list) runs after the updater.
  const custom = expandMacPackageTarget(macTarget({ macPackage: { updater: "dist/Demo.app.tar.gz" }, postSign: { cmd: "echo", args: ["done"] } }), { appRoot });
  assert.deepEqual(custom.postSign.map((c) => c.cmd), [process.execPath, "echo"]);
  assert.equal(custom.postSign[0].args.at(-1), "dist/Demo.app.tar.gz");
  const listed = expandMacPackageTarget(macTarget({ macPackage: { updater: true }, postSign: [{ cmd: "a" }, { cmd: "b" }] }), { appRoot });
  assert.deepEqual(listed.postSign.map((c) => c.cmd), [process.execPath, "a", "b"]);
});

test("macPackage without updater leaves postSign alone and refuses a bad updater value", () => {
  assert.equal(expandMacPackageTarget(macTarget(), { appRoot }).postSign, undefined);
  assert.equal(expandMacPackageTarget(macTarget({ macPackage: { updater: false } }), { appRoot }).postSign, undefined);
  const keep = { cmd: "echo" };
  assert.deepEqual(expandMacPackageTarget(macTarget({ macPackage: { updater: false }, postSign: keep }), { appRoot }).postSign, keep);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { updater: 1 } }), { appRoot }), /updater must be true/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { updater: "out.zip" } }), { appRoot }), /\.tar\.gz/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { updater: "../out.tar.gz" } }), { appRoot }), /stay inside the app/);
});

// ---- iosPackage (bogusyogi/rightkit#349) ----------------------------------------------------------------------------
const IOS_CONTRACT = "ios-xcodebuild-archive-automatic-v1";
const iosTarget = (extra = {}) => ({
  signed: true,
  iosPackage: { project: "ios/Pulse.xcodeproj", projectSpec: "ios/project.yml", scheme: "Pulse", teamId: "6KLGD3LLKF", bundleId: "dev.orthic.pulse.ios", archive: "build/ios/Pulse.xcarchive", ipa: "build/ios/export/Pulse.ipa" },
  artifacts: ["build/ios/export/Pulse.ipa"],
  ...extra,
});

test("iosPackage is validated strictly and kept as a recipe spec; there is no hook to expand into", () => {
  const out = expandPackageRecipeTarget(iosTarget(), { platform: "ios", appRoot });
  assert.equal(out.iosPackage, undefined);
  assert.equal(out.signingContract, IOS_CONTRACT);
  assert.equal(out.recipe.kind, "iosPackage");
  assert.equal(out.recipe.spec.configuration, "Release");
  assert.equal(out.recipe.spec.teamId, "6KLGD3LLKF");
  assert.equal(out.prePackage, undefined);
  assert.equal(out.package, undefined);
  assert.deepEqual(out.artifacts, ["build/ios/export/Pulse.ipa"]);
});

test("iosPackage refuses unknown keys, hand-written scripts, credentials, another signing contract and an unlisted IPA", () => {
  const cfg = { platform: "ios", appRoot };
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ prePackage: { cmd: "scripts/appstore-archive.sh" } }), cfg), PackageRecipeTargetError);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ package: { cmd: "node" } }), cfg), /unknown key/);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ notarize: { file: "x.dmg" } }), cfg), /unknown key/);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ appStoreConnect: { keyPath: "~/AuthKey.p8" } }), cfg), /credentials never belong in a target/);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ signingContract: "android-aab-upload-key-v1" }), cfg), /signingContract/);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ signed: false }), cfg), /signed: true/);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ artifacts: [] }), cfg), /artifacts must list iosPackage\.ipa/);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ iosPackage: { ...iosTarget().iosPackage, certificate: "Apple Distribution" } }), cfg), /unknown key\(s\): certificate/);
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ iosPackage: { ...iosTarget().iosPackage, teamId: undefined } }), cfg), /teamId is required/);
});

test("iosPackage is not accepted on another platform, and a plain ios target without it passes through", () => {
  assert.throws(() => expandPackageRecipeTarget(iosTarget(), { platform: "android", appRoot }), /not valid on android/);
  const plain = { signed: true, package: { cmd: "node" } };
  assert.equal(expandPackageRecipeTarget(plain, { platform: "ios", appRoot }), plain);
});

test("targets.ios.distribution is allowed for apps that also ship desktop, and validated at build like the upload does", () => {
  const distribution = { provider: "app-store-connect", appId: "1234567890", bundleId: "dev.orthic.pulse.ios", groups: ["Internal"] };
  const out = expandPackageRecipeTarget(iosTarget({ distribution }), { platform: "ios", appRoot });
  assert.equal(out.recipe.kind, "iosPackage");
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ distribution: { ...distribution, apiKeyPath: "/x/AuthKey.p8" } }), { platform: "ios", appRoot }),
    (error) => error instanceof PackageRecipeTargetError && /targets\.ios\.distribution\.apiKeyPath is refused/.test(error.message));
  assert.throws(() => expandPackageRecipeTarget(iosTarget({ distribution: { ...distribution, groups: undefined } }), { platform: "ios", appRoot }),
    (error) => error instanceof PackageRecipeTargetError && /groups is required/.test(error.message));
});

// ---- broker-managed Cargo target directory outside the app (bogusyogi/rightkit#924) ----

test("managed target outside the app: winPackage plans verified copies, declared paths stay app-relative", () => {
  const managedRoot = path.resolve(appRoot, "..", ".rightkit-managed");
  const targetDir = path.join(managedRoot, "rightkit-build-control", "ws", "h", "g", "1", "t");
  const spec = { winPackage: { installer: "nsis", productName: "Demo", updater: true, cargoTargetRoot: true } };
  const out = expandWinPackageTarget(winTarget(spec), { appRoot, config: {}, env: {}, resolveTargetRoot: () => targetDir, managedRoots: [managedRoot] });
  const raw = "src-tauri/target/x86_64-pc-windows-msvc/release/demo.exe";
  const installer = "src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/Demo_1.0.0_x64-setup.exe";
  const realRaw = path.resolve(targetDir, "x86_64-pc-windows-msvc/release/demo.exe");
  const realInstaller = path.resolve(targetDir, "x86_64-pc-windows-msvc/release/bundle/nsis/Demo_1.0.0_x64-setup.exe");
  // Every later step sees the unchanged app-relative paths.
  assert.deepEqual(out.sign.prePackageFiles, [raw]);
  assert.deepEqual(out.sign.files, [installer]);
  const pre = planOf(out.prePackage);
  assert.deepEqual(pre.stability.files, [raw]);
  assert.deepEqual(pre.cleanup.remove, [raw, installer]);
  assert.deepEqual(pre.stage, { post: [{ from: realRaw, to: raw, fresh: true }], resolve: { manifest: path.join(appRoot, "src-tauri", "Cargo.toml"), expected: targetDir } });
  // tauri bundle embeds the EXE from the real target directory: the signed copy goes back first, the installer comes out fresh.
  const bundle = planOf(out.package);
  assert.deepEqual(bundle.steps.map((step) => [step.phase, step.args.slice(0, 3)]), [["build", ["exec", "tauri", "bundle"]]]);
  assert.deepEqual(bundle.stage, { pre: [{ from: raw, to: realRaw }], verify: [{ app: raw, real: realRaw }], resolve: { manifest: path.join(appRoot, "src-tauri", "Cargo.toml"), expected: targetDir }, post: [{ from: realInstaller, to: installer, fresh: true }] });
  assert.equal(out.package.timeoutMs, DEFAULT_WIN_TIMEOUT_MS);
  assert.equal(out.package.env.TAURI_SIGNING_PRIVATE_KEY, "");
  // The scan sees the bundle step through the wrapper.
  assert.ok(expandRecipeBuildCommands(out.package, { root: appRoot }).length >= 2);
});

test("managed target outside the app: macPackage stages the built .app only", () => {
  const managedRoot = path.resolve(appRoot, "..", ".rightkit-managed");
  const targetDir = path.join(managedRoot, "t");
  const out = expandMacPackageTarget(macTarget({ macPackage: { cargoTargetRoot: true } }), { appRoot, env: {}, resolveTargetRoot: () => targetDir, managedRoots: [managedRoot] });
  assert.equal(out.notarize.app, "src-tauri/target/universal-apple-darwin/release/bundle/macos/Demo.app");
  assert.deepEqual(planOf(out.prePackage).stage, { post: [{ from: path.resolve(targetDir, "universal-apple-darwin/release/bundle/macos/Demo.app"), to: out.notarize.app, fresh: true }], resolve: { manifest: path.join(appRoot, "src-tauri", "Cargo.toml"), expected: targetDir } });
});

test("a target directory outside the app and outside every managed root is still refused with the same message", () => {
  const managedRoot = path.resolve(appRoot, "..", ".rightkit-managed");
  const unmanaged = () => path.resolve(appRoot, "..", "elsewhere");
  const spec = { winPackage: { installer: "nsis", productName: "Demo", updater: true, cargoTargetRoot: true } };
  assert.throws(() => expandWinPackageTarget(winTarget(spec), { appRoot, config: {}, env: {}, resolveTargetRoot: unmanaged, managedRoots: [managedRoot] }), /the Cargo target directory .* is outside the app, so src-tauri\/target\/x86_64-pc-windows-msvc\/release\/demo\.exe cannot be addressed by an app-relative path; point CARGO_TARGET_DIR inside the app or declare the artifact paths yourself/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { cargoTargetRoot: true } }), { appRoot, env: {}, resolveTargetRoot: unmanaged, managedRoots: [managedRoot] }), /outside the app/);
  // The managed root itself is not a managed target directory.
  assert.throws(() => expandWinPackageTarget(winTarget(spec), { appRoot, config: {}, env: {}, resolveTargetRoot: () => managedRoot, managedRoots: [managedRoot] }), /outside the app/);
});

test("a target directory inside the app plans no stage and keeps the existing shape", () => {
  const managedRoot = path.resolve(appRoot, "..", ".rightkit-managed");
  const inside = path.join(appRoot, ".cargo-target");
  const out = expandWinPackageTarget(winTarget({ winPackage: { installer: "nsis", productName: "Demo", updater: true, cargoTargetRoot: true } }), { appRoot, config: {}, env: {}, resolveTargetRoot: () => inside, managedRoots: [managedRoot, appRoot] });
  assert.equal(planOf(out.prePackage).stage, undefined);
  assert.equal(out.package.cmd, "pnpm");
  assert.deepEqual(out.sign.prePackageFiles, [".cargo-target/x86_64-pc-windows-msvc/release/demo.exe"]);
});


// ---- stageSidecars and nativeHelpers (Mac release lane) ----

const helperEntry = (extra = {}) => ({ name: "menu", package: "macos-native/Pkg", product: "Menu", kind: "app", embed: "Contents/Library/LoginItems/Menu.app", universal: true, info: { bundleId: "com.example.menu", uiElement: true }, ...extra });
const cloudEntry = (extra = {}) => ({ name: "cloud", package: "macos-native/Cloud", product: "rightkit-cloudkit-helper", kind: "app", embed: "Contents/Library/LoginItems/Cloud.app", universal: true, executable: "Cloud", entitlements: "src-tauri/cloud.plist", provisioningProfile: "src-tauri/p.provisionprofile", info: { bundleId: "com.example.next" }, ...extra });

test("macPackage.stageSidecars stages for the build triple first and verifies the universal sidecars before the Tauri build", () => {
  const out = expandMacPackageTarget(macTarget({ macPackage: { stageSidecars: true, prepare: [{ cmd: "node", args: ["scripts/a.mjs"] }] } }), { appRoot });
  const plan = planOf(out.prePackage);
  assert.deepEqual(plan.steps.map((step) => `${step.phase}:${step.cmd}`), ["prepare:right-release", "prepare:node", "build:pnpm"]);
  assert.deepEqual(plan.steps[0].args, ["stage-sidecar", "--target", "universal-apple-darwin", "--if-stale"]);
  assert.deepEqual(plan.verifySidecars, { receipt: "src-tauri/binaries/stage-sidecar.json", target: "universal-apple-darwin" });
  const custom = planOf(expandMacPackageTarget(macTarget({ macPackage: { stageSidecars: { config: "release/right-release.config.mjs", receipt: "src-tauri/stage/receipt.json" } } }), { appRoot }).prePackage);
  assert.deepEqual(custom.steps[0].args, ["stage-sidecar", "--target", "universal-apple-darwin", "--if-stale", "--config", "release/right-release.config.mjs"]);
  assert.equal(custom.verifySidecars.receipt, "src-tauri/stage/receipt.json");
  // A thin build stages its own triple and has nothing universal to verify.
  const thin = planOf(expandMacPackageTarget(macTarget({ macPackage: { triple: "aarch64-apple-darwin", stageSidecars: true }, notarize: { app: "src-tauri/target/aarch64-apple-darwin/release/bundle/macos/Demo.app", file: "dist/Demo.dmg" } }), { appRoot }).prePackage);
  assert.deepEqual(thin.steps[0].args, ["stage-sidecar", "--target", "aarch64-apple-darwin", "--if-stale"]);
  assert.equal(thin.verifySidecars, undefined);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { stageSidecars: { receipt: "../x.json" } } }), { appRoot }), /receipt/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { stageSidecars: { nope: 1 } } }), { appRoot }), /unknown key/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { stageSidecars: "yes" } }), { appRoot }), /true or/);
  // The step is the one `right-release` the recipe launches through this package's own CLI; the scan still sees every step.
  assert.ok(expandRecipeBuildCommands(out.prePackage, { root: appRoot }).some((step) => step.cmd === "right-release" && step.args[0] === "stage-sidecar"));
});

test("macPackage.nativeHelpers builds and embeds after the app build and derives the inside-out signing config", () => {
  const out = expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry(), cloudEntry()], postBuild: [{ cmd: "ditto", args: ["a", "b"] }] }, sign: { identifiers: { "Contents/MacOS/x": "com.example.x" } } }), { appRoot, config: { version: "1.2.3" } });
  const plan = planOf(out.prePackage);
  assert.deepEqual(plan.steps.map((step) => step.phase), ["build", "postBuild"]);
  assert.equal(plan.nativeHelpers.app, out.notarize.app);
  assert.equal(plan.nativeHelpers.version, "1.2.3");
  assert.equal(plan.nativeHelpers.configuration, "release");
  assert.equal(plan.nativeHelpers.forceArch, undefined);
  assert.deepEqual(plan.nativeHelpers.helpers.map((helper) => helper.name), ["menu", "cloud"]);
  assert.deepEqual(out.sign.nestedCode, { "Contents/Library/LoginItems/Menu.app": { identifier: "com.example.menu" }, "Contents/Library/LoginItems/Cloud.app": { identifier: "com.example.next", entitlements: "src-tauri/cloud.plist" } });
  assert.deepEqual(out.sign.identifiers, { "Contents/MacOS/x": "com.example.x" }, "other sign keys are kept");
  assert.equal(out.macPackage, undefined);
  // Explicit nestedCode entries for other paths are kept; redeclaring a helper path is refused.
  const merged = expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry()] }, sign: { nestedCode: { "Contents/Helpers/h": {} } } }), { appRoot, config: { version: "1.0.0" } });
  assert.deepEqual(Object.keys(merged.sign.nestedCode).sort(), ["Contents/Helpers/h", "Contents/Library/LoginItems/Menu.app"]);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry()] }, sign: { nestedCode: { "Contents/Library/LoginItems/Menu.app": {} } } }), { appRoot, config: { version: "1.0.0" } }), /must not redeclare/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry()] }, sign: { entitlements: { "Contents/Library/LoginItems/Menu.app": "e.plist" } } }), { appRoot, config: { version: "1.0.0" } }), /must not redeclare/);
});

test("nativeHelpers on a universal app must be universal; a thin triple forces its arch; strict validation and the version are enforced", () => {
  const cfg = { appRoot, config: { version: "1.0.0" } };
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry({ universal: false })] } }), cfg), /must declare universal: true/);
  const thin = planOf(expandMacPackageTarget(macTarget({ macPackage: { triple: "x86_64-apple-darwin", nativeHelpers: [helperEntry({ universal: false })] }, notarize: { app: "src-tauri/target/x86_64-apple-darwin/release/bundle/macos/Demo.app", file: "dist/Demo.dmg" } }), cfg).prePackage);
  assert.equal(thin.nativeHelpers.forceArch, "x86_64");
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry({ package: "../escape" })] } }), cfg), /nativeHelpers\[0\]\.package/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry({ bogus: 1 })] } }), cfg), /unknown key "bogus"/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [helperEntry()] } }), { appRoot, config: {} }), /needs the release config version/);
  assert.throws(() => expandMacPackageTarget(macTarget({ macPackage: { nativeHelpers: [] } }), cfg), /non-empty array/);
});
