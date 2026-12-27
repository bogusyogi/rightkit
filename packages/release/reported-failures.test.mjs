// One test per failure an app reported against the release tool on 22 December 2026 (ids: RUSTRIGHT-GATE-ARCHITECTURE-SSOT.md section 2).
import assert from "node:assert/strict";
import { withoutGit } from "./test-support/fixture-git.mjs";
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { after, test } from "node:test";
import { setTimeout as sleep } from "node:timers/promises";
import { FILES_ROWS } from "./admission-files.mjs";
import { HOST_ROWS } from "./admission-host.mjs";
import { describeRegistryError } from "./admission.mjs";
import { COMPILE_TIER_IDS, guardCommand } from "./app-check.mjs";
import { beforeCompile } from "./before-compile.mjs";
import { assertCommittedCheckoutClean } from "./committed-source.mjs";
import { completeProductionGroups, productionClosure } from "./npm-license-notices.mjs";
import { canonicalRepositoryIdentity, verifyRepositoryRegistration } from "./ownership-approval.mjs";
import { checkApp } from "./ownership-mandatory-set.mjs";
import { DEFAULT_WIN_TIMEOUT_MS } from "./package-recipe-targets.mjs";
import { ownershipCheck } from "./preflight.mjs";
import { processGroupCpuSeconds, progressFolders } from "./process-liveness.mjs";
import { createCredentialStore } from "./protected-credentials.mjs";
import { provisionModelBundle } from "./provision-model-bundle.mjs";
import { publishLocalCargo, rateLimitWaitMs } from "./publish-local-cargo.mjs";
import { installable, publishLocalNpm } from "./publish-local-npm.mjs";
import { ensureLegacyTargetLink } from "./release-cache-mode.mjs";
import { plantedTargets } from "./release-artifact-path.mjs";
import { CONTENT_ONLY_MARKER, QA_RULES } from "./qa-control-scan.mjs";
import { RightKitRegistryError } from "./rightkit-registry-resolver.mjs";
import { refreshSignedAppManifests } from "./runtime-manifest-refresh.mjs";
import { assertCleanSource } from "./source-gate.mjs";
import { sidecarsMissingFromApp, stageSidecars } from "./stage-sidecar.mjs";
import { restoreUnsignedApp, treeDigests } from "./unsigned-app.mjs";
import { buildStapledSwiftMacDmg } from "./swift-mac-dmg.mjs";
import { main as webBuild } from "./web-build.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
function folder(files = {}) {
  const dir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-reported-")));
  made.push(dir);
  put(dir, files);
  return dir;
}
function put(dir, files) {
  for (const [rel, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, rel)), { recursive: true });
    fs.writeFileSync(path.join(dir, rel), text);
  }
}
const git = (dir, ...args) => withoutGit(dir, args) ? "" : execFileSync("git", ["-C", dir, "-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false", ...args], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim();
function checkout(files) {
  const dir = folder(files);
  git(dir, "init", "-q");
  git(dir, "add", "-A");
  git(dir, "commit", "-q", "-m", "app");
  return dir;
}
const row = (id) => FILES_ROWS.find((r) => r.id === id);
const asked = (id, root, config = {}, more = {}) => row(id).run({ root, config: { app: "demo", version: "1.0.0", ...config }, platform: "mac", exists: fs.existsSync, fs, ...more });

test("L247: a compile that works is seen as working, by its own CPU and in the folder it writes to, on this system", async () => {
  const busy = spawn(process.execPath, ["-e", "const end = Date.now() + 20000; while (Date.now() < end);"], { detached: process.platform !== "win32", stdio: "ignore" });
  try {
    let seconds = null;
    for (let i = 0; i < 20 && !(seconds > 0); i += 1) { await sleep(500); seconds = processGroupCpuSeconds(busy.pid); }
    assert.ok(seconds > 0, `CPU of a busy step: ${seconds}`);
  } finally { busy.kill("SIGKILL"); }
  const answer = (over) => processGroupCpuSeconds(41, { platform: "win32", run: (cmd, args) => { assert.equal(cmd, "powershell.exe"); assert.match(args.at(-1), /\b41\b/); return { status: 0, stdout: "12.5\r\n", ...over }; } });
  assert.equal(answer({}), 12.5, "Windows");
  assert.equal(answer({ stdout: "12,5\r\n" }), 12.5, "a Windows that writes a decimal comma");
  assert.equal(answer({ status: 1, stdout: "" }), null, "no answer is not zero");
  assert.deepEqual(progressFolders({ CARGO_TARGET_DIR: "/t", CARGO_BUILD_BUILD_DIR: "/machine", CARGO_BUILD_TARGET_DIR: "/b" }, { appCache: "/a/.cache" }), ["/t", "/b", "/machine", "/a/.cache"]);
});

test("L248: a Windows package may take as long as a cold compile of an app and its engine", () => {
  assert.ok(DEFAULT_WIN_TIMEOUT_MS >= 60 * 60 * 1000, `${DEFAULT_WIN_TIMEOUT_MS / 60000} minutes`);
});

test("L249: the finished app is refused when a declared sidecar is not in it, on either system", () => {
  const manifest = { sidecars: [{ kind: "cargo-bin", package: "engine", manifestPath: "Cargo.toml" }] };
  const mac = "aarch64-apple-darwin", win = "x86_64-pc-windows-msvc";
  const root = folder({ "Demo.app/Contents/MacOS/demo": "app" });
  const app = [{ role: "app", source: path.join(root, "Demo.app"), restoreTo: "Demo.app" }];
  const missing = () => sidecarsMissingFromApp({ platform: "mac", payload: app, manifest, targets: [mac], env: {} });
  const [staged] = missing();
  assert.match(staged, /engine-aarch64-apple-darwin$/, "staged beside the app, not in it");
  put(root, { "Demo.app/Contents/MacOS/engine": "engine" });
  assert.deepEqual(missing(), []);
  const windows = (payload) => sidecarsMissingFromApp({ platform: "win", payload, manifest, targets: [win], env: {} });
  const [exe] = windows([{ role: "exe", restoreTo: "target/release/demo.exe" }]);
  assert.match(exe, /engine-x86_64-pc-windows-msvc\.exe$/);
  assert.deepEqual(windows([{ role: "exe", restoreTo: "target/release/demo.exe" }, { role: "externalBin", restoreTo: exe }]), []);
});

test("L257 L258 L259: what a build refuses for its pins and packages is refused before anything compiles, by name", async () => {
  const root = checkout({
    "package.json": "{\"name\":\"demo\",\"version\":\"1.0.0\",\"dependencies\":{\"@rightkit/theme\":\"0.3.1\"}}",
    "pnpm-lock.yaml": `lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      '@rightkit/theme':\n        specifier: 0.3.1\n        version: 0.3.1\n\npackages:\n\n  '@rightkit/theme@0.3.1':\n    resolution: {integrity: sha512-${"A".repeat(86)}==}\n\nsnapshots:\n\n  '@rightkit/theme@0.3.1': {}\n`,
    "src-tauri/Cargo.toml": "[package]\nname = \"demo\"\nversion = \"1.0.0\"\nedition = \"2021\"\n", "src-tauri/Cargo.lock": "version = 4\n", "src-tauri/src/main.rs": "fn main() {}\n", "src-tauri/tauri.conf.json": "{\"version\":\"1.0.0\"}",
    "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.0.0", buildInputs: { include: ["src-tauri", "package.json", "pnpm-lock.yaml"] }, distribution: { provider: "github-releases", repository: "bogusyogi/demo" }, targets: { mac: { macPackage: {}, notarize: { app: "Demo.app", file: "Demo.dmg" } } } }) });
  const ownership = (repo, options) => ownershipCheck(repo, { ...options, evidenceFactory: () => ({ ok: false, floor: { ok: true, problems: [] }, evidence: {}, result: { violations: [{ fingerprint: "dependency-not-allowlisted", name: "left-pad", file: "src-tauri/Cargo.toml", line: 0 }], problems: [], coverage: [], covered: [] } }) });
  assert.match(ownership(root, {}).detail, /dependency-not-allowlisted \(left-pad\) at src-tauri\/Cargo\.toml/);
  assert.match(describeRegistryError(new RightKitRegistryError("stale-pin", "RightKit pins are behind the latest published version: @rightkit/theme 0.3.1"), "demo"), /@rightkit\/theme 0\.3\.1/);
  // The command itself, with the registries out of reach and a disk that is never large enough.
  const env = { NODE_OPTIONS: `${process.env.NODE_OPTIONS ?? ""} --import=data:text/javascript,import%20https%20from%22node:https%22;globalThis.fetch=async()=>{throw%20new%20Error("offline")};https.get=()=>{throw%20new%20Error("offline")}`, RIGHT_RELEASE_MIN_FREE_GB: "999999999" };
  const before = Object.fromEntries(Object.keys(env).map((name) => [name, process.env[name]]));
  Object.assign(process.env, env);
  try {
    const { problems, output } = await beforeCompile({ cwd: root, configName: "right-release.config.json", platform: "mac" });
    assert.ok(problems.some((p) => /^the build would refuse/.test(p)), problems.join("\n"));
    assert.match(output, /\[FAIL\] disk: /, "L306: what packaging refuses on the machine is said before the compile");
    assert.match(output, /rightkit-registry gave no answer, so the build asks it/, "no answer is not a refusal");
    assert.doesNotMatch(output, /artifact-storage/, "what only a doctor reports stops no build");
  } finally { for (const [name, value] of Object.entries(before)) { if (value === undefined) delete process.env[name]; else process.env[name] = value; } }
});

test("L291: a version already sealed from another commit is refused before the compile", async () => {
  const root = checkout({ "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.2.3", targets: { mac: {} } }) });
  const ask = async () => (await beforeCompile({ cwd: root, configName: "right-release.config.json", platform: "mac", worker: () => ({ status: 0, output: "" }) })).problems.join("\n");
  assert.doesNotMatch(await ask(), /already sealed/);
  const other = "a".repeat(40);
  put(root, { [`.right-release/sealed/demo-1.2.3-aaaaaaaa/mac/release-manifest.json`]: JSON.stringify({ app: "demo", version: "1.2.3", commit: other }) });
  assert.match(await ask(), /version-already-sealed: .*demo version 1\.2\.3 is already sealed from commit a{40}.*bump the version/s);
  // MailRight and RightPass, 22 December: the config takes its version from another file.
  const other2 = checkout({ "package.json": JSON.stringify({ version: "1.2.3" }), "right-release.config.mjs": `import { readFileSync } from "node:fs";\nconst { version } = JSON.parse(readFileSync(new URL("./package.json", import.meta.url), "utf8"));\nexport default { schema: 1, app: "demo", version, targets: { mac: {} } };\n` });
  put(other2, { [`.right-release/sealed/demo-1.2.3-aaaaaaaa/mac/release-manifest.json`]: JSON.stringify({ app: "demo", version: "1.2.3", commit: other }) });
  const loaded = await beforeCompile({ cwd: other2, configName: "right-release.config.mjs", platform: "mac", worker: () => ({ status: 0, output: "" }) });
  assert.equal(loaded.problems.filter((p) => /^version-already-sealed: .*demo version 1\.2\.3 is already sealed/.test(p)).length, 1, loaded.problems.join("\n"));
});

test("L298: a folder named among the files to seal is refused before the compile", async () => {
  const ask = async (artifacts) => (await beforeCompile({ cwd: checkout({ "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.2.3", targets: { win: { artifacts } } }) }), configName: "right-release.config.json", platform: "win", worker: () => ({ status: 0, output: "" }) })).problems.join("\n");
  for (const folder of ["src-tauri/target/release/bundle/nsis", "out/portable/", { file: "bundle\\msi" }]) assert.match(await ask([folder]), /targets\.win\.artifacts names the folder/);
  assert.doesNotMatch(await ask(["out/bundle/nsis/Demo-setup.exe", { file: "out/demo" }]), /names the folder/);
});

test("L262 L264: the licence hash an app compiles, and every hash in its legal manifest, is compared with the files", () => {
  const text = "Terms.\n";
  const manifest = JSON.stringify({ schema: 2, suite: "right-suite-desktop", appKey: "demo", acceptanceVersion: "1", documents: [{ role: "terms", path: "terms.md", sha256: "0".repeat(64), treatment: "agree", material: true }] });
  const root = folder({ "legal/terms.md": text, "legal/legal-manifest.json": manifest, "src-tauri/src/shell/config.rs": `const LEGAL_MANIFEST_SHA256: &str =\n    "${"1".repeat(64)}";\n` });
  const legal = { legal: { manifest: "legal/legal-manifest.json", tauriConfig: "src-tauri/tauri.conf.json" } };
  const found = asked("legal-documents", root, legal);
  assert.equal(found.length, 2, found.join("\n"));
  assert.match(found[1], /src-tauri\/src\/shell\/config\.rs compiles LEGAL_MANIFEST_SHA256 1{64}, but legal\/legal-manifest\.json is/);
  put(root, { "src-tauri/src/shell/config.rs": `const LEGAL_MANIFEST_SHA256: &str =\n    "${sha(manifest)}";\n` });
  assert.ok(!asked("legal-documents", root, legal).some((p) => p.includes("LEGAL_MANIFEST_SHA256")));
});

test("L281: a window granted core:default and an unpatched Tauri runtime are refused before the app is linked", () => {
  const lock = (source) => `[[package]]\nname = "tauri-runtime-wry"\nversion = "2.12.3"\nsource = "${source}"\n`;
  const root = folder({ "src-tauri/capabilities/main.json": "{\"permissions\":[\"core:default\",\"core:event:default\"]}", "src-tauri/Cargo.lock": lock("registry+https://github.com/rust-lang/crates.io-index") });
  const buildInputs = () => ({ ok: true, value: { nativeLayout: { lockPath: path.join(root, "src-tauri", "Cargo.lock") } } });
  assert.match(asked("window-permissions", root).join(), /main\.json grants core:default/);
  assert.match(asked("tauri-runtime-patched", root, {}, { buildInputs }).join(), /src-tauri\/Cargo\.lock locks the unpatched tauri-runtime-wry 2\.12\.3/);
  put(root, { "src-tauri/capabilities/main.json": "{\"permissions\":[\"core:event:default\"]}", "src-tauri/Cargo.lock": lock("git+https://github.com/bogusyogi/rightkit?tag=trw-2.12.3-rk1#c2c31daf") });
  assert.deepEqual(asked("window-permissions", root), []);
  assert.equal(asked("tauri-runtime-patched", root, {}, { buildInputs }), undefined);
});

test("L260 L268: Legion's own files and a generated AGENTS.md do not make a checkout dirty; any other change does", () => {
  const root = checkout({ "AGENTS.md": "rules\n", "src/main.rs": "fn main() {}\n" });
  put(root, { ".legion/state.json": "{}", "AGENTS.md": "newer rules\n" });
  const status = () => execFileSync("git", ["-C", root, "status", "--porcelain=v1", "-z", "--untracked-files=all"], { encoding: "utf8" });
  assert.equal(assertCommittedCheckoutClean(root), true);
  assert.doesNotThrow(() => assertCleanSource({ status: status() }));
  put(root, { "src/main.rs": "fn main() { todo!() }\n" });
  assert.throws(() => assertCommittedCheckoutClean(root), /tracked or untracked changes/);
  assert.throws(() => assertCleanSource({ status: status() }), /src\/main\.rs/);
});

test("L261: a model download without its token is reported as a download, not as an upload", async () => {
  const pins = [{ path: "model.bin", sha256: "a".repeat(64), size: 3 }];
  await assert.rejects(provisionModelBundle({ id: "small", pins, dest: "models/small", source: { r2: { bucket: "models" } } }, { appRoot: folder(), env: {} }),
    (error) => /fetching model\.bin failed .*download .*needs CLOUDFLARE_API_TOKEN/.test(error.message) && !/UPLOAD/.test(error.message));
});

test("L263: an optional package pnpm skipped for this system does not stop the licence notices; any other missing one does", () => {
  const root = folder({ "node_modules/canvas/package.json": "{}" });
  const other = "canvas-android-arm64";
  const tree = [{ dependencies: { canvas: { version: "1.0.10", path: path.join(root, "node_modules/canvas"), optionalDependencies: { [other]: { version: "1.0.10", path: path.join(root, "node_modules", other) } } } } }];
  const groups = { MIT: [{ name: "canvas", versions: ["1.0.10"], paths: [path.join(root, "node_modules/canvas")] }] };
  const run = (skipped) => completeProductionGroups(groups, productionClosure(tree, new Set(skipped)), () => groups);
  assert.deepEqual(run([`${other}@1.0.10`]), groups);
  assert.throws(() => run([]), /canvas-android-arm64@1\.0\.10/);
});

test("L266: npm publish says published only when an install can resolve the version", () => {
  const list = (versions, tags) => () => ({ status: 0, stdout: JSON.stringify({ versions, "dist-tags": tags }) });
  assert.equal(installable(list({ "1.0.0": {} }, { latest: "1.0.0" }), "@rightkit/x", "1.0.1", null), false, "the version is not listed yet");
  assert.equal(installable(list({ "1.0.1-rc.1": {} }, { rc: "1.0.0" }), "@rightkit/x", "1.0.1-rc.1", "rc"), false, "its tag still points at the older one");
  assert.equal(installable(list({ "1.0.1-rc.1": {} }, { rc: "1.0.1-rc.1" }), "@rightkit/x", "1.0.1-rc.1", "rc"), true);
  const manifest = { name: "@rightkit/ci", version: "9.9.9" };
  const archive = path.join(folder({ "rightkit-ci-9.9.9.tgz": "packed bytes" }), "rightkit-ci-9.9.9.tgz");
  const shasum = createHash("sha1").update("packed bytes").digest("hex");
  let published = false;
  const said = [];
  const run = (command, args) => {
    if (command === "git") return { status: 0, stdout: args[0] === "rev-parse" ? `${"a".repeat(40)}\n` : args[0] !== "show" ? "" : args[1].endsWith(".gate.toml") ? "" : JSON.stringify(manifest) };
    if (/(^|\\)tar(\.exe)?$/.test(command)) return { status: 0, stdout: JSON.stringify(manifest) };
    if (command === "curl") return !published ? { status: 0, stdout: "{}\n404" } : args.at(-1).endsWith("/9.9.9") ? { status: 0, stdout: `${JSON.stringify({ version: "9.9.9", dist: { shasum } })}\n200` } : { status: 0, stdout: JSON.stringify({ versions: {}, "dist-tags": {} }) };
    if (args.includes("publish") || command === "npm") published = true;
    return { status: 0, stdout: "" };
  };
  assert.throws(() => publishLocalNpm(["npm", "--package", "@rightkit/ci", "--commit", "a".repeat(40), "--archive", archive], { run, log: (l) => said.push(l), platform: "win32", npmrc: () => "x", exists: () => true, verifyTries: 2, verifyDelaySeconds: 0 }), /is on npm, but installs still cannot resolve it/);
  assert.ok(!said.some((l) => /9\.9\.9 published/.test(l)), said.join("\n"));
});

test("L267: a target folder's old link that points at nothing is passed over when the stored app is put back", () => {
  const work = folder({ "app/Demo.app/Contents/MacOS/demo": "app" });
  const root = folder({ "src-tauri/Cargo.toml": "" });
  fs.symlinkSync(path.join(root, "gone"), path.join(root, "src-tauri", "target"), process.platform === "win32" ? "junction" : "dir");
  const restoreTo = "src-tauri/target/release/bundle/macos/Demo.app";
  const expected = Object.fromEntries(Object.entries(treeDigests(path.join(work, "app/Demo.app"))).map(([k, v]) => [`Demo.app/${k}`, v]));
  restoreUnsignedApp({ workDir: work, document: { payload: [{ role: "app", store: "Demo.app", restoreTo }] }, expected, resolve: (p) => path.join(root, p) });
  assert.equal(fs.readFileSync(path.join(root, restoreTo, "Contents/MacOS/demo"), "utf8"), "app");
  const cache = folder(), link = path.join(root, "linked");
  fs.symlinkSync(path.join(root, "gone"), link, process.platform === "win32" ? "junction" : "dir");
  assert.equal(ensureLegacyTargetLink({ targetLink: link, cacheTarget: cache, fs }).action, "linked");
  assert.equal(fs.realpathSync(link), cache);
});

test("L304: the target folder a local package left is no reason to refuse the next build; one in the commit is", () => {
  const root = folder({ ".gitignore": "/target/\n", "Cargo.toml": "", "target/aarch64-apple-darwin/release/bundle/macos/Demo.app/demo": "app" });
  const git = (...args) => execFileSync("git", ["-C", root, ...args]);
  const planted = () => plantedTargets(root, [{ prefix: "target", dir: "/elsewhere" }]);
  assert.deepEqual(planted(), [path.join(root, "target")], "a folder git cannot answer for is refused");
  git("init", "-q");
  assert.deepEqual(planted(), []);
  git("add", "-f", "target");
  assert.deepEqual(planted(), [path.join(root, "target")]);
  git("rm", "-r", "-q", "--cached", "target");
  fs.rmSync(path.join(root, ".gitignore"));
  assert.deepEqual(planted(), [path.join(root, "target")]);
  fs.rmSync(path.join(root, "target"), { recursive: true });
  assert.deepEqual(planted(), []);
});
test("L274: a repository on the shipped list is admitted on a host whose own trust file does not know it", () => {
  const trust = { schema: 1, revokedKeyIds: [], verifiedTrackingEvidence: [], minimumScannerVersion: "1.0", minimumCatalogVersion: "1.0", repositories: [], hosts: {} };
  const shipped = [{ repositoryIdentity: canonicalRepositoryIdentity("https://github.com/bogusyogi/demo.git"), roots: ["."], visibility: "private" }];
  const ask = (list) => verifyRepositoryRegistration(trust, "https://github.com/bogusyogi/demo.git", { shipped: list });
  const got = ask(shipped);
  assert.ok(got.ok, got.problems.join("; "));
  assert.match(got.warnings[0], /shipped list/);
  assert.deepEqual(ask([]).problems, ["repository is not registered in protected trust"]);
});

test("L275: a rate limited crates.io publish waits the time it is told and tries again; any other refusal ends it", async () => {
  const now = Date.parse("Tue, 22 Dec 2026 08:00:00 GMT");
  assert.equal(rateLimitWaitMs("status 429 Too Many Requests: try again after Tue, 22 Dec 2026 08:01:00 GMT or email", now), 65_000);
  assert.equal(rateLimitWaitMs("429 Too Many Requests", now), 60_000);
  assert.equal(rateLimitWaitMs("error: crate version is already uploaded", now), null);
  const commit = "8".repeat(40), slept = [];
  const run = (cmd, args) => (cmd === "git" ? { status: 0, stdout: args[0] === "show" ? "[package]\nname = \"rightkit-demo\"\nversion = \"0.1.0\"\n" : commit } : { status: 1, stderr: "" });
  let asks = 0;
  const fetchImpl = async () => { asks += 1; return asks === 1 ? { status: 429, ok: false } : { status: 404, ok: false }; };
  const stop = () => { throw new Error("reached the gate's answer"); };
  await assert.rejects(publishLocalCargo(["--crate", "rightkit-demo", "--commit", commit], { run, fetchImpl, readStored: stop, log: () => {}, sleep: async (ms) => { slept.push(ms); } }), /reached the gate's answer/);
  assert.deepEqual(slept, [60_000], "the index was asked again after its wait");
});

test("OW-05: tauri-shell stands in for @rightkit/tauri, below its own minimum it does not", () => {
  const judged = (version) => checkApp(folder({ "package.json": JSON.stringify({ name: "demo", dependencies: { "@rightkit/tauri-shell": version } }) }), { profile: "desktop" }).owners.find((o) => o.owner === "@rightkit/tauri").status;
  assert.equal(judged("0.1.4"), "ok");
  assert.equal(judged("0.1.0"), "missing");
});

test("L284: a browser mock in the web files is refused by the web build, before the app around them is compiled", async () => {
  const root = folder({ "src-tauri/tauri.conf.json": JSON.stringify({ build: { frontendDist: "../dist" } }), "right-release.config.json": "{}", "dist/index.js": "export const ok = 1;\n" });
  const run = () => webBuild(["--config", path.join(root, "right-release.config.json")], { env: {}, requireDoor: () => null, spawnSyncFn: () => ({ status: 0 }), log: () => {}, loadConfig: async () => ({ config: { web: { build: [{ cmd: "node", args: ["build.mjs"] }] }, targets: {} } }) });
  assert.equal(await run(), 0);
  put(root, { "dist/index.js": "if (import.meta.env.VITE_RIGHTKIT_QA) start(\"VITE_RIGHTKIT_QA\");\n" });
  await assert.rejects(run(), /the web build: a release web bundle must not contain browser-QA mocks/);
});

test("L285: a switch name a release may not contain is refused from the source, with every other finding in one report", () => {
  const root = folder({ "src-tauri/src/main.rs": "fn main() { if std::env::args().any(|a| a == \"--qa\") {} }\n", "src-tauri/src/notes.rs": "// \"--qa\" is refused\npub fn a() {}\n" });
  const found = asked("switch-names-in-source", root);
  assert.equal(found.length, 1, found.join("\n"));
  assert.match(found[0], /src-tauri\/src\/main\.rs holds the switch name "--qa"/);
});

test("L286: a file bundled to a folder name, or two files to one name, is refused before the compile", () => {
  const conf = (resources) => ({ "src-tauri/tauri.conf.json": JSON.stringify({ bundle: { resources } }) });
  const root = folder({ "legal/a.txt": "a", "legal/b.txt": "b", ...conf({ "../legal/a.txt": "legal/third-party/", "../legal/b.txt": "legal/third-party/" }) });
  const found = asked("bundled-files", root);
  assert.equal(found.length, 2, found.join("\n"));
  assert.match(found[0], /bundles the file \.\.\/legal\/a\.txt as "legal\/third-party\/"/);
  put(root, conf({ "../legal/a.txt": "legal/notice.txt", "../legal/b.txt": "legal/notice.txt" }));
  assert.match(asked("bundled-files", root).join(), /as the same "legal\/notice\.txt"/);
  put(root, conf({ "../legal/a.txt": "legal/third-party/a.txt", "../legal/b.txt": "legal/third-party/b.txt" }));
  assert.deepEqual(asked("bundled-files", root), []);
});

test("#2087: a sidecar block the staging step would refuse, and a bundled program nothing stages, are refused before the compile", () => {
  const root = folder({ "src-tauri/tauri.conf.json": JSON.stringify({ bundle: { externalBin: ["binaries/engine", "binaries/stream"] } }) });
  const ask = (sidecars, extra = {}) => asked("declared-sidecars", root, { sidecars }, { target: { macPackage: {}, ...extra } });
  const engine = { kind: "cargo-bin", package: "engine", manifestPath: "Cargo.toml" };
  assert.match(ask({ sidecars: [{ ...engine, profiles: ["x"] }] }).join(), /profiles/);
  assert.deepEqual(ask({ sidecars: [engine] }), ["src-tauri/tauri.conf.json bundles binaries/stream, which no sidecar of the release config puts in place"]);
  assert.deepEqual(ask({ sidecars: [engine] }, { externalBin: { names: ["stream"] } }), []);
});

test("#722: signing the DMG leaves the runtime manifests of the stapled app alone; signing the app refreshes them (MailRight)", () => {
  const manifest = "Contents/Resources/onnx/manifest.json";
  const stale = JSON.stringify({ files: [{ path: "lib.dylib", sha256: sha("unsigned"), bytes: 8 }] });
  const root = folder({ [`Demo.app/${manifest}`]: stale, "Demo.app/Contents/Resources/onnx/lib.dylib": "signed bytes", "Demo.dmg": "dmg" });
  const [app, dmg] = ["Demo.app", "Demo.dmg"].map((name) => ({ file: path.join(root, name), options: [] }));
  const read = () => fs.readFileSync(path.join(app.file, manifest), "utf8");
  refreshSignedAppManifests({ phase: "dmg-signing", entries: [dmg], manifests: [manifest] });
  assert.equal(read(), stale);
  refreshSignedAppManifests({ phase: "signing", entries: [app], manifests: [manifest] });
  assert.equal(JSON.parse(read()).files[0].sha256, sha("signed bytes"));
  assert.throws(() => refreshSignedAppManifests({ phase: "signing", entries: [dmg], manifests: [manifest] }), /needs a \.app entry/);
});
test("L305: a sidecar whose source changed since it was staged is built again, not taken from the last receipt", async () => {
  const root = folder({ "Cargo.toml": "[package]\nname = \"core\"\nversion = \"0.1.0\"\n", "tool.txt": "one" });
  const manifest = [{ kind: "resource", from: "tool.txt", to: "src-tauri/resources/tool.txt" }];
  const stage = () => stageSidecars({ appRoot: root, manifest, target: "aarch64-apple-darwin", ifStale: true });
  await stage();
  const staged = path.join(root, "src-tauri/resources/tool.txt");
  assert.equal(fs.readFileSync(staged, "utf8"), "one");
  put(root, { "tool.txt": "two" });
  await stage();
  assert.equal(fs.readFileSync(staged, "utf8"), "two");
});
test("L306: a lockfile whose bytes are not the commit's is refused before the compile", async () => {
  const root = checkout({ "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.2.3", targets: { mac: {} } }), "pnpm-lock.yaml": "lockfileVersion: '9.0'\n" });
  const ask = async () => (await beforeCompile({ cwd: root, configName: "right-release.config.json", platform: "mac", worker: () => ({ status: 0, output: "" }) })).problems.join("\n");
  assert.doesNotMatch(await ask(), /^lockfile: /m);
  for (const end of ["\n", "\r\n"]) {
    put(root, { "pnpm-lock.yaml": `lockfileVersion: '9.1'${end}` });
    assert.match(await ask(), /^lockfile: release lockfile pnpm-lock\.yaml: source bytes differ/m);
  }
  put(root, { "pnpm-lock.yaml": "lockfileVersion: '9.0'\r\n" }); // the same lock, as Git writes it in a Windows checkout
  assert.doesNotMatch(await ask(), /^lockfile: /m);
});

test("L307: a command, argument, event or permission the two sides of a Tauri app disagree on is refused before the compile", async () => {
  const app = (over = {}) => checkout({
    "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.2.3", targets: { mac: {} } }),
    "package.json": "{\"name\":\"demo\",\"version\":\"1.2.3\"}", "src-tauri/tauri.conf.json": "{\"version\":\"1.2.3\",\"identifier\":\"app.demo\"}",
    "src-tauri/build.rs": "fn main() { tauri_build::try_build(tauri_build::Attributes::new().app_manifest(tauri_build::AppManifest::new().commands(&[\"save_note\", \"stop\"]))).unwrap(); }\n",
    "src-tauri/capabilities/default.json": "{\"identifier\":\"default\",\"windows\":[\"main\"],\"permissions\":[\"allow-save-note\",\"allow-stop\"]}",
    "src-tauri/src/lib.rs": `#[tauri::command]
async fn save_note(note_id: String, tag: Option<String>, state: tauri::State<'_, Notes>, app: tauri::AppHandle) -> Result<(), String> { app.emit("note-saved", 1); Ok(()) }
#[tauri::command]
fn stop() {}
pub fn run() { tauri::Builder::default().invoke_handler(tauri::generate_handler![save_note, stop]); }
`,
    "src/app.ts": `import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
void invoke<{ id: string; at: number }>("save_note", { noteId: "1" });
void invoke("stop");
void listen<number>("note-saved", () => {});
`, ...over });
  const ask = async (over) => (await beforeCompile({ cwd: app(over), configName: "right-release.config.json", platform: "mac", worker: () => ({ status: 0, output: "" }) })).problems.filter((p) => p.startsWith("tauri-contract")).join("\n");
  assert.equal(await ask(), "");
  const web = (text) => ({ "src/app.ts": `import { invoke } from "@tauri-apps/api/core";\nimport { listen } from "@tauri-apps/api/event";\n${text}\n` });
  assert.match(await ask(web('invoke("save_notes", { noteId: "1" });')), /src\/app\.ts:3 calls the command save_notes, which src-tauri\/src\/lib\.rs:5 does not register/);
  assert.match(await ask(web('invoke("save_note", { note_id: "1" });')), /calls save_note without noteId and with note_id, which it does not read/);
  assert.match(await ask(web('void listen<number>("note-stored", () => {});')), /listens for the event note-stored, which nothing in the app sends/);
  assert.match(await ask({ "src-tauri/capabilities/default.json": "{\"identifier\":\"default\",\"windows\":[\"main\"],\"permissions\":[\"allow-stop\"]}" }), /registers save_note, which no capability allows/);
  assert.equal(await ask(web("const name = pick(); invoke(name, { any: 1 }); invoke(\"save_note\", given);")), "", "what is not written out is not judged");
});

test("L308: a host that cannot read the upload token still builds; the token is asked for by the upload", () => {
  const root = checkout({ "package.json": "{\"name\":\"demo\",\"version\":\"1.0.0\"}", "pnpm-lock.yaml": "lockfileVersion: '9.0'\n", "src-tauri/tauri.conf.json": "{\"version\":\"1.0.0\"}",
    "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.0.0", buildInputs: { include: ["src-tauri", "package.json", "pnpm-lock.yaml"] }, distribution: { provider: "r2-rightapps" }, targets: { mac: { macPackage: {}, updater: { artifacts: ["a.tar.gz"] }, notarize: { app: "Demo.app", file: "Demo.dmg" } } } }) });
  // A program that answers every read of the keychain with nothing, as a blank entry does.
  const empty = fs.mkdtempSync(path.join(os.tmpdir(), "rk-no-token-")); fs.writeFileSync(path.join(empty, "security"), "#!/bin/sh\nexit 0\n", { mode: 0o755 });
  const env = { ...process.env, PATH: `${empty}${path.delimiter}${process.env.PATH}` };
  for (const name of Object.keys(env)) if (/TOKEN|CLOUDFLARE/i.test(name)) delete env[name];
  const ask = (...args) => { const r = spawnSync(process.execPath, [path.join(import.meta.dirname, "release.mjs"), ...args, "--platform", "mac", "--config", path.join(root, "right-release.config.json")], { cwd: root, env, encoding: "utf8" }); return r.stdout + r.stderr; };
  const before = ask("--before-compile");
  assert.match(before, /NOT RUN host-r2: /, before);
  assert.doesNotMatch(before, /Cloudflare API token/, before);
  assert.match(before, /preflight found/, "the other checks were asked");
  // The doctor still asks, and says which of the two it found: nothing stored, or a blank entry.
  const doctor = (readKeychain) => HOST_ROWS.find((row) => row.id === "host-r2").run({ mode: "doctor", env: {}, hostPlatform: "darwin", config: { distribution: { provider: "r2-rightapps" } }, target: {},
    credentialStore: createCredentialStore({ env: {}, platform: "darwin", readKeychain, readFile: () => undefined }) }).join("\n");
  assert.match(doctor(() => undefined), /Cloudflare API token is not in the protected credential store/);
  assert.match(doctor(() => "\n"), /Cloudflare API token is in the protected credential store but blank/);
});

test("L309: the check before a compile runs in any checkout, at any commit; the doctor still wants the main one on a branch", () => {
  const root = checkout({ "package.json": "{\"name\":\"demo\",\"version\":\"1.0.0\"}", "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
    "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.0.0", buildInputs: { include: ["package.json", "pnpm-lock.yaml"] }, distribution: { provider: "r2-rightapps" }, targets: { mac: {} } }) });
  // One rule refuses both a worktree and a detached commit; a second checkout is not made here (G23).
  execFileSync("git", ["checkout", "-q", "--detach"], { cwd: root });
  const ask = (flag) => { const r = spawnSync(process.execPath, [path.join(import.meta.dirname, "release.mjs"), flag, "--platform", "mac", "--config", path.join(root, "right-release.config.json")], { cwd: root, encoding: "utf8" }); return r.stdout + r.stderr; };
  const before = ask("--before-compile");
  assert.doesNotMatch(before, /primary Git/, before);
  assert.match(before, /preflight found/, "the checks themselves were asked");
  assert.match(ask("--doctor"), /detached HEAD is forbidden/);
});

test("L311: preflight names whatever `package` refuses in a commit, so nothing is refused after the build", async () => {
  const root = checkout({ "package.json": "{\"name\":\"demo\",\"version\":\"1.0.0\"}",
    "right-release.config.json": JSON.stringify({ schema: 1, app: "demo", version: "1.0.0", targets: { mac: {} } }) });
  const packaged = guardCommand({ args: ["package", "--platform", "mac"], cwd: root, env: {} });
  const rules = [...new Set(packaged.lines.join("\n").match(new RegExp(`(?<![\\w-])(${[...COMPILE_TIER_IDS].join("|")})(?![\\w-])`, "g")))];
  assert.ok(rules.includes("lint-waiver-added"), packaged.lines.join("\n"));
  const { problems } = await beforeCompile({ cwd: root, configName: "right-release.config.json", platform: "mac", worker: () => ({ status: 0, output: "" }) });
  for (const rule of rules) assert.ok(problems.some((problem) => problem.startsWith(`${rule}: `)), `${rule} is refused by package and not named before it: ${problems.join("\n")}`);
});

test("L310: the installer of the one app that may inspect its content is built; no other app gets that, nor that app without its marker", { skip: process.platform !== "darwin" }, async () => {
  const tmp = fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()), "rk-dmg-")); made.push(tmp);
  const devtools = QA_RULES.find((rule) => rule.id === "tauri-devtools").signatures.map((signature) => signature.text);
  const dmg = async (name, texts, options) => {
    const app = path.join(tmp, name, "App.app"), out = path.join(tmp, name, "App.dmg");
    fs.mkdirSync(path.join(app, "Contents", "MacOS"), { recursive: true });
    fs.writeFileSync(path.join(app, "Contents", "Info.plist"), '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleExecutable</key><string>app</string></dict></plist>\n');
    fs.writeFileSync(path.join(app, "Contents", "MacOS", "app"), Buffer.concat([Buffer.from([0xcf, 0xfa, 0xed, 0xfe]), Buffer.alloc(64), Buffer.from(texts.join("\0"))]));
    await buildStapledSwiftMacDmg({ app, out, options: { volname: "App" } }, { run: () => ({ status: 0 }), log: () => {}, ...options });
    return fs.existsSync(out);
  };
  assert.equal(await dmg("allowed", [...devtools, CONTENT_ONLY_MARKER], { allowContentOnlyDevtools: true }), true);
  await assert.rejects(dmg("other", [...devtools, CONTENT_ONLY_MARKER], {}), /Tauri devtools/);
  await assert.rejects(dmg("unmarked", devtools, { allowContentOnlyDevtools: true }), /Tauri devtools/);
});
