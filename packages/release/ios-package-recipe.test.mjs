// iOS project outside the app folder, and build settings that come from the environment.
import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { archiveArgv, assertProjectRootInRepository, iosNativeCwd, redactBuildSettings, resolveEnvBuildSettings, validateIosPackageConfig } from "./ios-package-recipe.mjs";
import { nativeToolLaunch } from "./native-adapters.mjs";

const config = {
  projectRoot: "../ios", project: "Demo.xcodeproj", scheme: "Demo", teamId: "ABCDE12345", bundleId: "com.example.demo",
  buildSettingsFromEnv: { MODEL_URL: "DEMO_MODEL_URL" }, archive: "out/Demo.xcarchive", ipa: "out/Demo.ipa",
};
const repo = path.resolve("demo-repo");
const app = path.join(repo, "app");
const git = () => ({ status: 0, stdout: `${repo}\n` });
const fs = { realpathSync: (file) => file };

test("a project beside the app folder is archived from a directory that holds both", () => {
  const spec = validateIosPackageConfig(config);
  assertProjectRootInRepository(spec, app, { run: git, fs });
  assert.equal(iosNativeCwd(spec, app), repo);
  const args = archiveArgv(spec, { root: app, buildNumber: "1", settings: { MODEL_URL: "https://models.example/a" } });
  assert.equal(args[1], path.join(repo, "ios", "Demo.xcodeproj"));
  assert.ok(args.includes("MODEL_URL=https://models.example/a"));
  assert.equal(nativeToolLaunch("xcodebuild", args, { cwd: repo }).refusal, undefined);
});

test("a projectRoot that leaves the repository is refused", () => {
  const spec = validateIosPackageConfig({ ...config, projectRoot: "../../elsewhere" });
  assert.throws(() => assertProjectRootInRepository(spec, app, { run: git, fs }), /leaves the git repository/);
  assert.throws(() => validateIosPackageConfig({ ...config, projectRoot: repo }), /relative/);
  assert.throws(() => validateIosPackageConfig({ ...config, project: "../Demo.xcodeproj" }), /stay inside/);
});

test("a missing environment value fails closed and values are redacted from output", () => {
  const spec = validateIosPackageConfig(config);
  assert.throws(() => resolveEnvBuildSettings(spec, {}), { code: "IOS_PACKAGE_BUILD_SETTING_MISSING" });
  assert.throws(() => resolveEnvBuildSettings(spec, { DEMO_MODEL_URL: " " }), { code: "IOS_PACKAGE_BUILD_SETTING_MISSING" });
  assert.ok(archiveArgv(spec, { root: app, buildNumber: "1" }).includes("MODEL_URL=<env DEMO_MODEL_URL>"));
  const values = resolveEnvBuildSettings(spec, { DEMO_MODEL_URL: "https://models.example/a" });
  const out = redactBuildSettings("MODEL_URL=https://models.example/a\nexport MODEL_URL\\=https\\://models.example/a\nok", values);
  assert.doesNotMatch(out.replaceAll("\\", ""), /models\.example/);
  assert.match(out, /ok$/);
});
