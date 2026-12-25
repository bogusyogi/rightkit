import assert from "node:assert/strict";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import test from "node:test";
import { gzipSync } from "node:zlib";
import { spawnSync } from "node:child_process";
import { assertSafeMembers, placeHelperApps, tarMembers, validateHelperApps } from "./helper-apps.mjs";
import { checkSignedMacCode, machoFiles } from "./mac-code-check.mjs";
import { macCodesignArgs } from "./mac-sign-core.mjs";
import { planMacSigning, validateMacSigningConfig } from "./mac-signing-matrix.mjs";
import { expandMacPackageTarget } from "./package-recipe-targets.mjs";
import { validateRecipePlan } from "./recipe-build.mjs";
import { archiveTar } from "./stage-sidecar.mjs";
import { tempRoot } from "./test-support/temp-roots.mjs";

const APP = "src-tauri/target/universal-apple-darwin/release/bundle/macos/Demo.app";
const helper = (extra = {}) => ({ from: "vendor/mpv.tar.gz", to: "Contents/Helpers/mpv.app", licence: "Contents/Resources/LICENSE", entitlements: "mpv.plist", ...extra });
const target = (helpers = [helper()], extra = {}) => ({
  signed: true,
  macPackage: { helperApps: helpers },
  notarize: { app: APP, file: "dist/Demo_universal.dmg", profile: "apple-dev-notary" },
  ...extra,
});
const plist = (...keys) => `<plist version="1.0"><dict>${keys.map((key) => `<key>${key}</key><true/>`).join("")}</dict></plist>`;
const put = (root, relative, bytes = "") => {
  const file = path.join(root, ...relative.split("/"));
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, bytes);
  return file;
};
const MACHO = Buffer.from("cffaedfe0c000001", "hex");
const FAT = Buffer.from("cafebabe00000002", "hex");
const CLASS = Buffer.from("cafebabe0000003d", "hex");

test("a helper goes only to Contents/Helpers/<Name>.app and names its licence text", () => {
  assert.equal(validateHelperApps([helper()]).length, 1);
  for (const to of ["Contents/MacOS/mpv.app", "Contents/SharedSupport/mpv.app", "Contents/Helpers/a/mpv.app", "Contents/Helpers/mpv.app/Contents/Helpers/b.app", "Contents/Helpers/mpv"]) {
    assert.throws(() => validateHelperApps([helper({ to })]), /Contents\/Helpers\/<Name>\.app/, to);
  }
  assert.throws(() => validateHelperApps([helper({ licence: undefined })]), /licence is required/);
  assert.throws(() => validateHelperApps([helper({ licence: "../GPL" })]), /licence/);
  assert.throws(() => validateHelperApps([helper({ from: "../mpv.tar.gz" })]), /from/);
  assert.throws(() => validateHelperApps([helper({ archs: ["ppc"] })]), /archs/);
  assert.throws(() => validateHelperApps([helper(), helper({ to: "Contents/Helpers/MPV.app" })]), /must not repeat/);
});

test("right-release's own mac target takes helperApps: the build plan places them and signing gets their entitlements", () => {
  const appRoot = path.resolve("fixture-app");
  const out = expandMacPackageTarget(target(), { appRoot });
  const plan = validateRecipePlan(JSON.parse(out.prePackage.args.at(-1)));
  assert.deepEqual(plan.helperApps, { app: APP, helpers: [helper()] });
  assert.deepEqual(out.sign.nestedCode, { "Contents/Helpers/mpv.app": { entitlements: "mpv.plist" } });
  assert.deepEqual(out.recipe.helperApps, [helper()]);
  assert.throws(() => expandMacPackageTarget(target([helper()], { sign: { nestedCode: { "Contents/Helpers/mpv.app": {} } } }), { appRoot }), /declared again/);
});

test("an app wildcard that reaches into a helper is refused, so the helper's programs never get the app's rights", () => {
  const appRoot = path.resolve("fixture-app");
  const expand = (key) => expandMacPackageTarget(target([helper()], { sign: { entitlements: { [key]: "app.plist" } } }), { appRoot });
  for (const key of ["Contents/Helpers/**", "Contents/**", "**/*.dylib", "Contents/Helpers/mpv.app/Contents/*", "./Contents/Helpers/*/Contents/MacOS/*"]) assert.throws(() => expand(key), /reaches inside a helper app/, key);
  for (const key of ["Contents/Frameworks/*", "Contents/Helpers/other-tool", "Contents/MacOS/**"]) assert.ok(expand(key), key);
});

// One ustar member; `type` is the tar type flag: 0 file, 1 hard link, 2 symbolic link, 5 folder.
function member(name, { type = "0", link = "", body = "" } = {}) {
  const header = Buffer.alloc(512);
  header.write(name, 0);
  header.write("0000644\0", 100);
  header.write(`${Buffer.byteLength(body).toString(8).padStart(11, "0")}\0`, 124);
  header.write(type, 156);
  header.write(link, 157);
  header.write("ustar\0", 257);
  const data = Buffer.alloc(Math.ceil(Buffer.byteLength(body) / 512) * 512);
  data.write(body);
  return Buffer.concat([header, data]);
}
const tar = (...members) => Buffer.concat([...members, Buffer.alloc(1024)]);

test("the archive's own member list refuses hard links, a file through a link and data after the end", () => {
  assertSafeMembers(tarMembers(tar(member("a.app/", { type: "5" }), member("a.app/x", { body: "x" }), member("a.app/y", { type: "2", link: "x" }))));
  const refused = (members, message) => assert.throws(() => assertSafeMembers(tarMembers(tar(...members))), message);
  refused([member("a.app/x"), member("a.app/y", { type: "1", link: "a.app/x" })], /hard link/);
  refused([member("a.app/d", { type: "2", link: "/tmp" }), member("a.app/D/x")], /through a link/);
  refused([member("a.app/x"), member("a.app/x", { type: "2", link: "y" })], /names a link twice/);
  refused([member("../x")], /unsafe member/);
  refused([member("a.app/dev", { type: "3" })], /no file, folder or symbolic link/);
  const long = "13 path=a/../\n";
  refused([member("pax", { type: "x", body: `${long.length} path=a/../\n` }), member("a.app/x")], /unsafe member/);
  assert.throws(() => tarMembers(Buffer.concat([tar(member("a.app/x")), member("a.app/y")])), /after its end mark/);
});

function helperArchive(root, { licence = true } = {}) {
  const source = path.join(root, "src");
  put(source, "mpv.app/Contents/Info.plist", "<key>CFBundleExecutable</key><string>mpv</string>");
  put(source, "mpv.app/Contents/MacOS/mpv", MACHO);
  put(source, "mpv.app/Contents/Frameworks/libx.dylib", FAT);
  if (licence) put(source, "mpv.app/Contents/Resources/LICENSE", "GPL");
  mkdirSync(path.join(root, "vendor"), { recursive: true });
  const packed = spawnSync(archiveTar(), ["-czf", path.join("..", "vendor", "mpv.tar.gz"), "mpv.app"], { cwd: source, encoding: "utf8" });
  assert.equal(packed.status, 0, packed.stderr);
  put(root, "mpv.plist", plist("com.apple.security.cs.allow-unsigned-executable-memory"));
}
// `codesign --display --entitlements`: what the makers signed into each file.
const upstream = (cmd, args, options) => {
  if (cmd !== "codesign") return spawnSync(cmd, args, options);
  const file = args.at(-1);
  const keys = file.endsWith("libx.dylib") ? ["com.apple.security.cs.disable-library-validation"] : ["com.apple.security.cs.allow-unsigned-executable-memory", "com.apple.security.cs.allow-jit"];
  return { status: 0, stdout: plist(...keys) };
};

test("the helper is placed with its licence text, and each entitlement our signature drops is named per file", () => {
  const root = tempRoot("helper-apps");
  helperArchive(root);
  const app = path.join(root, "Demo.app");
  put(app, "Contents/Info.plist", "<key>CFBundleExecutable</key><string>demo</string>");
  const said = [];
  const result = placeHelperApps({ appRoot: root, app, helpers: [helper()], run: upstream, log: (line) => said.push(line) });
  assert.ok(existsSync(path.join(app, "Contents/Helpers/mpv.app/Contents/MacOS/mpv")));
  assert.equal(readFileSync(path.join(app, "Contents/Resources/LICENSES/mpv/LICENSE"), "utf8"), "GPL");
  assert.deepEqual(result.dropped.map((row) => [row.file, row.keys]).sort(), [
    ["Contents/Helpers/mpv.app/Contents/Frameworks/libx.dylib", ["com.apple.security.cs.disable-library-validation"]],
    ["Contents/Helpers/mpv.app/Contents/MacOS/mpv", ["com.apple.security.cs.allow-jit"]],
  ]);
  assert.equal(said.length, 2);
});

test("a helper with no licence text is refused", () => {
  const root = tempRoot("helper-apps-licence");
  helperArchive(root, { licence: false });
  const app = path.join(root, "Demo.app");
  mkdirSync(app, { recursive: true });
  assert.throws(() => placeHelperApps({ appRoot: root, app, helpers: [helper()], run: upstream }), /licence text Contents\/Resources\/LICENSE is not inside/);
});

test("the release signs inner code, then the helper, then the app, each with its own entitlements", () => {
  const root = tempRoot("helper-apps-order");
  helperArchive(root);
  put(root, "app.plist", plist("com.apple.security.network.client"));
  const app = path.join(root, APP);
  put(app, "Contents/Info.plist", "<key>CFBundleExecutable</key><string>demo</string>");
  put(app, "Contents/MacOS/demo", MACHO);
  placeHelperApps({ appRoot: root, app, helpers: [helper()], run: upstream });
  const out = expandMacPackageTarget(target([helper()], { sign: { prePackageFiles: [{ file: APP, entitlements: "app.plist" }] } }), { appRoot: root });
  const config = validateMacSigningConfig(out.sign, { root });
  const entries = config.entries.map((entry) => ({ ...entry, file: path.resolve(root, entry.file) }));
  const { nested, top } = planMacSigning({ entries, nestedCode: config.nestedCode, nestedSigning: config.nestedSigning, root });
  const calls = [...nested, ...top].map((entry) => macCodesignArgs({ ...entry, identity: "Developer ID Application: X (TEAM123456)" }));
  const signed = calls.map((args) => [path.relative(app, args.at(-1)).split(path.sep).join("/"), args.includes("--entitlements") ? path.basename(args[args.indexOf("--entitlements") + 1]) : null]);
  const helperAt = "Contents/Helpers/mpv.app";
  assert.deepEqual(signed, [
    [`${helperAt}/Contents/Frameworks/libx.dylib`, null],
    [`${helperAt}/Contents/MacOS/mpv`, null],
    [helperAt, "mpv.plist"],
    ["", "app.plist"],
  ]);
});

const signedRun = (app, about = () => ({})) => (cmd, args) => {
  const file = args.at(-1);
  const facts = { team: "TEAM123456", flags: "0x10000(runtime)", timestamp: true, archs: "x86_64 arm64", valid: true, ...about(path.relative(app, file).split(path.sep).join("/")) };
  if (cmd === "lipo") return { status: 0, stdout: `${facts.archs}\n` };
  if (args[0] === "--verify") return { status: facts.valid ? 0 : 1, stderr: facts.valid ? "" : `${file}: code object is not signed at all` };
  return { status: 0, stderr: `TeamIdentifier=${facts.team}\nCodeDirectory v=20500 flags=${facts.flags} hashes=1\n${facts.timestamp ? "Timestamp=25 Dec 2026" : "Signed Time=25 Dec 2026"}\n` };
};

test("the signed app is read by magic: every Mach-O, wherever it lies, and no Java class", () => {
  const app = path.join(tempRoot("helper-apps-check"), "Demo.app");
  put(app, "Contents/MacOS/demo", FAT);
  put(app, "Contents/SharedSupport/odd/notes.txt", MACHO);
  put(app, "Contents/Resources/Main.class", CLASS);
  assert.equal(machoFiles(app).length, 2);
  assert.equal(checkSignedMacCode({ app, universal: true, run: signedRun(app) }).checked, 2);
  const odd = (facts) => signedRun(app, (file) => (file.startsWith("Contents/SharedSupport") ? facts : {}));
  for (const [facts, message] of [[{ valid: false }, /no valid signature/], [{ team: "SOMEONE" }, /signed by SOMEONE/], [{ flags: "0x0(none)" }, /no hardened runtime/], [{ timestamp: false }, /no secure timestamp/], [{ archs: "arm64" }, /no x86_64/]]) {
    assert.throws(() => checkSignedMacCode({ app, universal: true, run: odd(facts) }), message);
  }
});

test("a universal app refuses a one-architecture helper unless the config says so", () => {
  const app = path.join(tempRoot("helper-apps-archs"), "Demo.app");
  put(app, "Contents/Helpers/mpv.app/Contents/MacOS/mpv", MACHO);
  const run = signedRun(app, (file) => (file.startsWith("Contents/Helpers") ? { archs: "arm64" } : {}));
  assert.throws(() => checkSignedMacCode({ app, universal: true, helpers: [helper()], run }), /the helper has no x86_64/);
  assert.equal(checkSignedMacCode({ app, universal: true, helpers: [helper({ archs: ["arm64"] })], run }).checked, 1);
});

test("the archive the release unpacks is checked before tar sees it", () => {
  const root = tempRoot("helper-apps-hostile");
  put(root, "vendor/mpv.tar.gz", gzipSync(tar(member("mpv.app/Contents/x"), member("mpv.app/Contents/y", { type: "1", link: "mpv.app/Contents/x" }))));
  put(root, "mpv.plist", plist());
  let ran = false;
  assert.throws(() => placeHelperApps({ appRoot: root, app: path.join(root, "Demo.app"), helpers: [helper()], run: () => { ran = true; return { status: 0 }; } }), /hard link/);
  assert.equal(ran, false);
});
