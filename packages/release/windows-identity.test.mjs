import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { expandPackageRecipeTarget } from "./package-recipe-targets.mjs";
import { buildWindowsIdentity, parseArgs } from "./windows-identity.mjs";
import { planWindowsIdentity } from "./windows-identity-plan.mjs";

// HeardRight's identity MSIX lost its producer when the old gate controller was deleted (#2300); its Tauri build then failed:
// "resource path `windows\\identity\\dist\\HeardRight.Identity.msix` doesn't exist".
const identity = {
  manifest: "src-tauri/windows/identity/AppxManifest.xml", out: "src-tauri/windows/identity/dist", package: "App.Identity.msix",
  assets: { files: [{ from: "src-tauri/icons/StoreLogo.png", to: "AppStoreLogo.png" }] },
};

function winTarget() {
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), "rk-identity-"));
  fs.mkdirSync(path.join(appRoot, "src-tauri"), { recursive: true });
  fs.writeFileSync(path.join(appRoot, "src-tauri", "Cargo.toml"), "[package]\nname = \"x\"\nversion = \"0.0.0\"\n");
  const exe = "src-tauri/target/x86_64-pc-windows-msvc/release/app.exe";
  const setup = "src-tauri/target/x86_64-pc-windows-msvc/release/bundle/nsis/setup.exe";
  const target = { signed: true, winPackage: { installer: "nsis", productName: "App", updater: false, rawExe: exe, installerFile: setup, prepare: [{ cmd: "right-release", args: ["web-build"] }] }, sign: { prePackageFiles: [exe], files: [setup] } };
  return { appRoot, target, base: { platform: "win", appRoot, env: {}, resolveTargetRoot: () => path.join(appRoot, "src-tauri", "target") } };
}
const prepareOf = (expanded) => JSON.parse(expanded.prePackage.args[expanded.prePackage.args.indexOf("--plan") + 1]).steps.filter((s) => s.phase === "prepare");

test("a declared windows.identity makes the identity MSIX the Windows recipe's first prepare row", () => {
  const { target, base } = winTarget();
  const steps = prepareOf(expandPackageRecipeTarget(target, { ...base, config: { version: "1.2.3", windows: { identity } } }));
  assert.deepEqual(steps[0], { phase: "prepare", cmd: "right-release", args: ["windows-identity"] });
  assert.deepEqual(steps[1].args, ["web-build"], "the app's own prepare rows follow");
  const without = prepareOf(expandPackageRecipeTarget(winTarget().target, { ...base, config: { version: "1.2.3" } }));
  assert.ok(!without.some((s) => s.args?.[0] === "windows-identity"), "no identity declared, no row");
});

test("windows-identity reads right-release.config.mjs by default, as a prepare row runs it from the app root", () => {
  assert.equal(parseArgs([]).config, "right-release.config.mjs");
  assert.equal(parseArgs(["--config", "x.mjs", "--json"]).config, "x.mjs");
  assert.throws(() => parseArgs(["--bogus"]), /unknown windows-identity argument/);
});

test("L269: the producer stamps the version, packs, round-trips, checks the PRI index and signs; a failure leaves no package", () => {
  const { plan, problems } = planWindowsIdentity({ version: "1.2.3", windows: { identity } });
  assert.deepEqual(problems, []);
  assert.equal(plan.msixVersion, "1.2.3.0");
  const appRoot = fs.mkdtempSync(path.join(os.tmpdir(), "rk-identity-build-"));
  fs.mkdirSync(path.join(appRoot, "src-tauri/windows/identity"), { recursive: true });
  fs.mkdirSync(path.join(appRoot, "src-tauri/icons"), { recursive: true });
  fs.writeFileSync(path.join(appRoot, identity.manifest), '<Package><Identity Name="Co.App" Publisher="CN=Co" Version="0.0.0.0" /></Package>');
  fs.writeFileSync(path.join(appRoot, "src-tauri/icons/StoreLogo.png"), "png");
  const calls = [];
  const run = (cmd, args) => {
    calls.push([path.basename(cmd), args[0]]);
    const at = (flag) => args[args.indexOf(flag) + 1];
    if (args[0] === "new") fs.writeFileSync(at("/of"), "pri");
    if (args[0] === "pack") fs.writeFileSync(at("/p"), "msix");
    if (args[0] === "unpack") { const d = at("/d"); fs.mkdirSync(path.join(d, "Assets"), { recursive: true }); for (const f of ["AppxManifest.xml", "resources.pri", "Assets/AppStoreLogo.png"]) fs.writeFileSync(path.join(d, f), "x"); }
    if (args[0] === "dump") fs.writeFileSync(at("/of"), "ms-resource://Co.App/Files/Assets/AppStoreLogo.png");
    return { status: 0, stdout: "", stderr: "" };
  };
  const tool = (name) => { const p = path.join(appRoot, name); fs.writeFileSync(p, ""); return { toolPath: p }; };
  const signed = [];
  const result = buildWindowsIdentity({ plan, appRoot }, { platform: "win32", run, findTool: tool, env: {}, sign: (file) => signed.push(path.basename(file)), log: () => {} });
  assert.equal(result.skipped, null);
  assert.deepEqual(signed, ["App.Identity.msix"]);
  const buildHalf = [];
  const unsignedResult = buildWindowsIdentity({ plan, appRoot }, { platform: "win32", run, findTool: tool, env: { RK_ADMISSION_STAGE: "build" }, sign: (file) => buildHalf.push(file), log: () => {} });
  assert.deepEqual(buildHalf, [], "build-app signs nothing: the sign half signs the stored MSIX");
  assert.ok(unsignedResult.files.some((f) => f.endsWith("App.Identity.msix")), "and still produces the package");
  assert.ok(calls.some(([, a]) => a === "pack") && calls.some(([, a]) => a === "dump"), "packed and the PRI index was checked");
  assert.ok(fs.existsSync(path.join(appRoot, identity.out, "external-assets/Assets/AppStoreLogo.png")));
  const asset = path.join(appRoot, identity.out, "external-assets/Assets/AppStoreLogo.png");
  const longAgo = new Date("2026-01-01T00:00:00Z");
  fs.utimesSync(asset, longAgo, longAgo);
  const packsBefore = calls.filter(([, a]) => a === "pack").length;
  const signedAgain = [];
  const second = buildWindowsIdentity({ plan: planWindowsIdentity({ version: "1.2.4", windows: { identity } }).plan, appRoot }, { platform: "win32", run, findTool: tool, env: {}, sign: (file) => signedAgain.push(path.basename(file)), log: () => {} });
  assert.equal(second.skipped, null, "an existing package is rebuilt, never reused");
  assert.equal(calls.filter(([, a]) => a === "pack").length, packsBefore + 1, "a second build with a new msixVersion packs again");
  assert.deepEqual(signedAgain, ["App.Identity.msix"], "and signs the new package");
  assert.equal(fs.statSync(asset).mtimeMs, longAgo.getTime(), "L269: an unchanged file keeps its time, so Tauri does not compile the app again");
  fs.rmSync(path.join(appRoot, identity.out), { recursive: true, force: true });
  const unsigned = () => buildWindowsIdentity({ plan, appRoot }, { platform: "win32", run, findTool: tool, env: {}, sign: () => { throw new Error("signing refused"); }, log: () => {} });
  assert.throws(unsigned, /signing refused/);
  assert.ok(!fs.existsSync(path.join(appRoot, identity.out, "App.Identity.msix")), "an unsigned package is removed, never left for the build to bundle");
  assert.equal(buildWindowsIdentity({ plan, appRoot }, { platform: "darwin" }).skipped, "not-windows");
});
