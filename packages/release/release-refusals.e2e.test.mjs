// Refusals of the real commands, each run as its own process on real files. Every case ends before a request leaves the machine.
import assert from "node:assert/strict";
import { withoutGit } from "./test-support/fixture-git.mjs";
import { spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const CLI = path.join(here, "cli", "right-release.mjs");
const UPLOAD = path.join(here, "upload-release.mjs");
const SECRET = `made-up-${randomBytes(12).toString("hex")}`;

// No real credential, gate step or release variable of this machine reaches a child.
const CLEAN_ENV = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/TOKEN|SECRET|PASSWORD|API_?KEY|CLOUDFLARE|APPLE|^ASC_|APP_STORE|^GATE_|^RK_|^RIGHT_?RELEASE|^RIGHTKIT/i.test(name)));

function temp(t) {
  const dir = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "rk-refusals-")));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
}
const put = (root, rel, text) => { fs.mkdirSync(path.dirname(path.join(root, rel)), { recursive: true }); fs.writeFileSync(path.join(root, rel), text); };
const config = (value) => `export default ${JSON.stringify(value)};\n`;

function node(script, args, { cwd, env = {} }) {
  const run = spawnSync(process.execPath, [script, ...args], { cwd, env: { ...CLEAN_ENV, ...env }, encoding: "utf8", timeout: 60_000, windowsHide: true });
  const output = `${run.stdout ?? ""}${run.stderr ?? ""}`;
  assert.equal(run.error, undefined, String(run.error));
  assert.ok(!output.includes(SECRET), "a command printed the made-up secret");
  return { status: run.status, output };
}

function refused(run, status, pattern, label) {
  assert.equal(run.status, status, `${label}: ${run.output}`);
  assert.match(run.output, pattern, label);
}

function git(cwd, ...args) {
  if (withoutGit(cwd, args)) return "";
  const run = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false", ...args], { cwd, encoding: "utf8", env: CLEAN_ENV });
  assert.equal(run.status, 0, run.stderr);
}

function repository(t, files) {
  const root = temp(t);
  git(root, "init", "-q", "-b", "main");
  for (const [rel, text] of Object.entries(files)) put(root, rel, text);
  git(root, "add", "-A");
  git(root, "commit", "-q", "-m", "fixture");
  return root;
}

const DISTRIBUTION = { provider: "app-store-connect", appId: "123456789", bundleId: "com.example.demo", groups: ["Team"] };
const uploadApp = (distribution) => ({ "right-release.config.mjs": config({ app: "demo", version: "1.0.0", distribution }) });
const EXISTING = ["--platform", "ios", "--marketing-version", "1.0.0", "--build-number", "7"];

test("iOS upload: a valid configuration gives a dry-run plan, and bad input or conflicting flags are refused before Apple", (t) => {
  const cwd = repository(t, uploadApp(DISTRIBUTION));
  const upload = (args, env) => node(UPLOAD, args, { cwd, env });

  refused(upload(EXISTING), 0, /dry-run[\s\S]*"Team"/, "the fixture itself is accepted");
  refused(upload([...EXISTING, "--internal-only", "--make-internal-only"]), 2, /mutually exclusive/, "two modes");
  refused(upload([...EXISTING, "--apply", "--dry-run"]), 2, /mutually exclusive/, "apply and dry run");
  refused(upload([...EXISTING, "--release", "demo-1.0.0-deadbeef"]), 2, /cannot be combined/, "a release and a version");
  refused(upload(["--platform", "ios", "--marketing-version", "1.0.0"]), 1, /IOS_UPLOAD_BUILD_REQUIRED/, "no build number");
  refused(upload(EXISTING, { DEMO_KEY_FILE: `-----BEGIN PRIVATE KEY-----\n${SECRET}\n-----END PRIVATE KEY-----` }), 1, /DEMO_KEY_FILE is refused/, "key material in the environment");
  if (process.platform !== "darwin") refused(upload([...EXISTING, "--apply"], { DEMO_SECRET: SECRET }), 1, /IOS_HOST_UNSUPPORTED/, "apply off macOS");

  refused(node(CLI, ["upload", ...EXISTING, "--build-number", "8"], { cwd, env: { DEMO_SECRET: SECRET } }), 2, /different values/, "two build numbers");
});

test("iOS upload: a wrong group list or distribution is refused before Apple", (t) => {
  for (const [label, change, pattern] of [
    ["empty group list", { groups: [] }, /distribution\.groups is required/],
    ["group that is not a name", { groups: [7] }, /distribution\.groups is required/],
    ["no groups", { groups: undefined }, /distribution\.groups is required/],
    ["a test bundle id", { bundleId: "com.example.demo.dev" }, /IOS_UPLOAD_TEST_BUNDLE/],
    ["a key path", { keyPath: SECRET }, /unknown release key\(s\): distribution\.keyPath/],
  ]) {
    const cwd = repository(t, uploadApp({ ...DISTRIBUTION, ...change }));
    refused(node(UPLOAD, EXISTING, { cwd }), 1, pattern, label);
  }
});

test("iOS upload --apply with no key in the Keychain is refused before Apple", { skip: process.platform !== "darwin" && "not run: the login Keychain exists only on macOS" }, (t) => {
  const absent = `rk-journey-absent-${randomBytes(8).toString("hex")}`;
  const cwd = repository(t, uploadApp({ ...DISTRIBUTION, credentials: { keyService: `${absent}.key`, keyIdService: `${absent}.id`, issuerService: `${absent}.issuer` } }));
  refused(node(UPLOAD, [...EXISTING, "--apply"], { cwd, env: { DEMO_SECRET: SECRET } }), 1, /is not in the login Keychain \(service rk-journey-absent-|GUI signing session|GUI \(Aqua\) session/, "no key");
});

test("the real CLI refuses an existing-build upload with no stored gate result, and every variant that names a release or another platform", (t) => {
  const cwd = repository(t, uploadApp(DISTRIBUTION));
  const cli = (...args) => node(CLI, ["upload", ...args, "--apply"], { cwd, env: { DEMO_SECRET: SECRET } });
  for (const args of [EXISTING, [...EXISTING, "--internal-only"], [...EXISTING, "--make-internal-only"]]) refused(cli(...args), 2, /refused at entry:/, args.join(" "));
  for (const args of [[...EXISTING, "--release", "demo-0.1.0-deadbeef"], ["--platform", "mac", "--marketing-version", "1.0.0", "--build-number", "7"], ["--platform", "ios", "--build-number", "7"]]) {
    refused(cli(...args), 2, /use ship --no-upload/, args.join(" "));
  }
});

const RECIPE = { project: "Demo.xcodeproj", scheme: "Demo", teamId: "ABCDE12345", bundleId: "com.example.demo", archive: "out/Demo.xcarchive", ipa: "out/Demo.ipa" };

test("iOS recipe: a wrong recipe or a path that may not leave the app is refused by the real CLI", (t) => {
  const check = (recipe) => {
    const cwd = temp(t);
    put(cwd, "right-release.config.mjs", config({ app: "demo", version: "1.0.0", releaseDependencies: { forbiddenCrates: [] }, targets: { ios: { signed: true, artifacts: ["out/Demo.ipa"], iosPackage: { ...RECIPE, ...recipe } } } }));
    return node(CLI, ["check-release-dependencies", "--platform", "ios"], { cwd, env: { DEMO_SECRET: SECRET } });
  };
  // An accepted recipe gets as far as the Cargo triple this target does not declare.
  refused(check({}), 1, /ios must declare cargoTarget/, "the fixture recipe is accepted");
  for (const [label, recipe, pattern] of [
    ["absolute projectRoot", { projectRoot: path.resolve(os.tmpdir()) }, /projectRoot must be a path relative/],
    ["project outside", { project: "../Demo.xcodeproj" }, /project must be relative and stay inside/],
    ["archive outside", { archive: "../Demo.xcarchive" }, /archive must be relative and stay inside/],
    ["unknown key", { shellScript: "x" }, /unknown key\(s\): shellScript/],
    ["debug configuration", { configuration: "Debug" }, /debug configuration/],
    ["a test bundle id", { bundleId: "com.example.demo.dev" }, /never go through the release lane/],
    ["a secret build setting", { extraBuildSettings: { API_TOKEN: SECRET } }, /looks like a secret/],
  ]) refused(check(recipe), 1, pattern, label);
});

test("model preflight: no token, a missing config and a bad section are refused without printing the token", (t) => {
  const cwd = temp(t);
  const r2 = { accountId: "a", bucket: "b", objects: [{ key: "x/y/z.bin", sizeBytes: 1 }] };
  put(cwd, "pinned.mjs", config({ modelDelivery: { r2 } }));
  put(cwd, "empty.mjs", config({ app: "demo" }));
  put(cwd, "bad.mjs", config({ modelDelivery: { r2: { ...r2, bucket: "" } } }));
  const preflight = (name, file, env) => node(CLI, ["model", "preflight", name, "--config", file], { cwd, env });
  refused(preflight("r2", "pinned.mjs"), 2, /CLOUDFLARE_API_TOKEN is not set/, "no token");
  refused(preflight("r2", "empty.mjs"), 2, /no modelDelivery\.r2 section/, "no r2 section");
  refused(preflight("worker", "empty.mjs"), 2, /no modelDelivery\.worker section/, "no worker section");
  refused(preflight("r2", "absent.mjs", { CLOUDFLARE_API_TOKEN: SECRET }), 1, /absent\.mjs/, "no config file");
  refused(preflight("r2", "bad.mjs", { CLOUDFLARE_API_TOKEN: SECRET }), 2, /r2\.bucket must be a non-empty string/, "bad section with a token set");
});

// The check ships as a module export with no command, so this runs it as an app's release script does: its own process, the package file,
// the real codesign, PlistBuddy and tar, and nothing passed in place of them.
function sidecarScript(dir) {
  put(dir, "check.mjs", [
    `import { checkSidecarIdentity } from ${JSON.stringify(pathToFileURL(path.join(here, "macos-sidecar-identity.mjs")).href)};`,
    "try { console.log(JSON.stringify(checkSidecarIdentity(JSON.parse(process.argv[2])))); }",
    "catch (error) { console.error(error.message); process.exit(1); }",
  ].join("\n"));
  return (input, env) => node(path.join(dir, "check.mjs"), [JSON.stringify({ appRoot: dir, appPath: "Demo.app", appName: "Demo", appId: "app.demo", sidecarPath: "Contents/MacOS/engine", sidecarId: "app.demo.engine", receiptKind: "identity", ...input })], { cwd: dir, env });
}

test("sidecar identity refuses to run off macOS", { skip: process.platform === "darwin" && "not run: this host is macOS" }, (t) => {
  refused(sidecarScript(temp(t))({}), 1, /must run on macOS/, "host");
});

test("sidecar identity: a one-byte change to the signed sidecar fails until it is acknowledged", { skip: process.platform !== "darwin" && "not run: needs codesign, PlistBuddy and macOS tar" }, (t) => {
  const dir = temp(t);
  const check = sidecarScript(dir);
  const tool = (command, args) => {
    const run = spawnSync(command, args, { cwd: dir, encoding: "utf8", env: CLEAN_ENV });
    assert.equal(run.status, 0, `${command}: ${run.stderr}`);
  };
  const writeApp = (engine) => {
    fs.rmSync(path.join(dir, "Demo.app"), { recursive: true, force: true });
    put(dir, "Demo.app/Contents/Info.plist", '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>app.demo</string></dict></plist>\n');
    put(dir, "Demo.app/Contents/MacOS/engine", engine);
    tool("codesign", ["--force", "--sign", "-", "--identifier", "app.demo.engine", path.join(dir, "Demo.app/Contents/MacOS/engine")]);
  };
  const seal = (release, engine, seconds) => {
    const sealed = path.join(dir, ".right-release", "sealed", release, "mac");
    put(sealed, "release-manifest.json", JSON.stringify({ files: [{ name: "Demo.app.tar.gz" }] }));
    writeApp(engine);
    tool("tar", ["-czf", path.join(sealed, "Demo.app.tar.gz"), "-C", dir, "Demo.app"]);
    fs.utimesSync(sealed, seconds, seconds);
  };
  const outcome = (run) => { assert.equal(run.status, 0, run.output); return JSON.parse(run.output); };
  const V1 = "#!/bin/sh\nexit 0\n";
  const V2 = "#!/bin/sh\nexit 1\n";

  writeApp(V1);
  const first = outcome(check({}));
  assert.equal(first.result, "baseline");
  assert.equal(JSON.parse(fs.readFileSync(path.join(dir, ".right-release", "receipts", "identity.json"), "utf8")).currentUnsignedSha256, first.current);

  seal("demo-old", V2, 1000);
  seal("demo-newer", V1, 2000);
  seal("demo-current", V2, 3000);
  const env = { RIGHT_RELEASE_RELEASE_ID: "demo-current" };
  writeApp(V1);
  assert.equal(outcome(check({}, env)).result, "unchanged", "compared with the newest other sealed release");

  writeApp(V2);
  const changed = check({}, env);
  refused(changed, 1, /unexpected unsigned sidecar digest change/, "one byte changed");
  const current = changed.output.match(/current=(\w+)/)?.[1];
  assert.equal(outcome(check({ acknowledgedDigest: current }, env)).result, "changed_acknowledged");

  refused(check({ appId: "app.other" }, env), 1, /candidate app identifier must be app\.other/, "app id");
  refused(check({ sidecarId: "app.other" }, env), 1, /identifier must be app\.other/, "sidecar id");
});
