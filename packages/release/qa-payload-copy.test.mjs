import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { PAYLOAD_STAGE_PREFIX, parsePayloadCopyConfig, preparePayloadCopy, selectPayloadMembers, unsafeSegmentReason } from "./qa-payload-copy.mjs";
import { hashAppExecutables, prepareInstalledArtifacts } from "./release-qa-installed.mjs";

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const PRANA = { winPrefix: "$INSTDIR.new", winExecutable: "pulse-hub.exe", macExecutable: "Contents/Helpers/Pulse.app/Contents/MacOS/pulse-hub" };
const exe = (label) => Buffer.concat([Buffer.from("MZ"), Buffer.from(label)]);
const macho = (label) => Buffer.concat([Buffer.from("cffaedfe", "hex"), Buffer.from(label)]);
const stagesIn = (root) => (fs.existsSync(root) ? fs.readdirSync(root).filter((entry) => entry.startsWith(PAYLOAD_STAGE_PREFIX)) : []);
const REDIRECTED = /[\\/]ClaudeProfiles(?:[\\/]|$)/i;

// Each fixture lives in its own folder of one temp root. Under a redirected agent profile the per-user installed root is the real
// account's, so the temp root moves next to this file instead, and a root that is still redirected fails the test.
function withTmp(body) {
  const base = REDIRECTED.test(os.tmpdir()) ? path.dirname(fileURLToPath(import.meta.url)) : os.tmpdir();
  const tmp = fs.realpathSync(fs.mkdtempSync(path.join(base, "rk-qa-payload-")));
  try {
    assert.ok(!REDIRECTED.test(tmp), `the test root ${tmp} is under a redirected agent profile, so it would stage into the real account's installed root`);
    const sub = (name) => { const dir = path.join(tmp, name); fs.mkdirSync(dir); return dir; };
    return body(tmp, sub);
  } finally { fs.rmSync(tmp, { recursive: true, force: true }); }
}

test("payloadCopy is read only from a plain qa.installed object that carries it, with fixed keys and values", () => {
  for (const value of [undefined, null, false, true, {}, { installDir: "C:\\x" }]) assert.equal(parsePayloadCopyConfig(value), null);
  const parsed = parsePayloadCopyConfig({ payloadCopy: PRANA });
  assert.deepEqual([...parsed.winPrefix], ["$INSTDIR.new"]);
  assert.equal(parsed.winExecutable, "pulse-hub.exe");
  assert.deepEqual([...parsed.macExecutable], ["Contents", "Helpers", "Pulse.app", "Contents", "MacOS", "pulse-hub"]);
  assert.deepEqual([...parsePayloadCopyConfig({ payloadCopy: { macExecutable: "Contents/MacOS/heardright_next_bin" } }).macExecutable], ["Contents", "MacOS", "heardright_next_bin"]);
  assert.deepEqual([...parsePayloadCopyConfig({ payloadCopy: { winPrefix: "$INSTDIR.new/Helpers", winExecutable: "a.exe" } }).winPrefix], ["$INSTDIR.new", "Helpers"]);
  const bad = [
    [{ payloadCopy: PRANA, installDir: "C:\\x" }, /no other qa\.installed key/],
    [{ payloadCopy: true }, /must be an object/],
    [{ payloadCopy: { ...PRANA, extra: "x" } }, /unknown keys/],
    [{ payloadCopy: { ...PRANA, winExecutable: "" } }, /non-empty string/],
    [{ payloadCopy: { ...PRANA, winPrefix: "C:\\Program Files\\App" } }, /must start with \$INSTDIR/],
    [{ payloadCopy: { ...PRANA, winPrefix: "$INSTDIR.new/../x" } }, /dot segment/],
    [{ payloadCopy: { ...PRANA, winPrefix: "$INSTDIR.new\\a/b" } }, /mixes separators/],
    [{ payloadCopy: { ...PRANA, winPrefix: "$INSTDIR.new/*" } }, /forbidden character/],
    [{ payloadCopy: { ...PRANA, winExecutable: "sub/a.exe" } }, /forbidden character/],
    [{ payloadCopy: { ...PRANA, winExecutable: "pulse-hub.dll" } }, /\.exe file name/],
    [{ payloadCopy: { ...PRANA, winExecutable: "uninstall.exe" } }, /\.exe file name/],
    [{ payloadCopy: { ...PRANA, macExecutable: "Contents/../x/y" } }, /dot segment/],
    [{ payloadCopy: { ...PRANA, macExecutable: "/Contents/MacOS/x" } }, /empty path segment/],
    [{ payloadCopy: { ...PRANA, macExecutable: "Contents\\MacOS\\x" } }, /\/ separators/],
    [{ payloadCopy: { ...PRANA, macExecutable: "MacOS/x" } }, /starts at Contents/],
    [{ payloadCopy: { ...PRANA, macExecutable: "Contents/x" } }, /starts at Contents/],
  ];
  for (const [value, pattern] of bad) assert.throws(() => parsePayloadCopyConfig(value), (error) => error.code?.startsWith("INSTALLED_QA_PAYLOAD_") && pattern.test(error.message), JSON.stringify(value));
});

test("a payload member name is one safe segment on every host", () => {
  for (const good of ["pulse-hub.exe", "Pulse Helper.exe", "icon@2x.png", ".gitkeep", "a~1.dll", "\u00dcn\u00efcode.txt"]) assert.equal(unsafeSegmentReason(good), null, good);
  const bad = ["", ".", "..", "a:b", "a.exe:stream", "a\\b", "a/b", "a*", "a?", "a<", "a|", "CON", "con.txt", "Aux", "NUL.", "com1", "LPT9.x", "trail.", "trail ", " lead", "@list", "a\u0001b", "a\u202eb", "x".repeat(256)];
  if (typeof "".isWellFormed === "function") bad.push("\ud800");
  for (const name of bad) assert.notEqual(unsafeSegmentReason(name), null, JSON.stringify(name));
});

test("only the configured subtree is selected, on whole segments, and any unsafe or colliding member refuses everything", () => {
  const picked = selectPayloadMembers([
    { name: "$INSTDIR.new/Helpers/a.exe" }, { name: "$INSTDIR.new/Helpers2/b.exe" }, { name: "$INSTDIR.new/Helpers" },
    { name: "$instdir.NEW/helpers/sub/c.dll" }, { name: "$INSTDIR/Helpers/d.exe" }, { name: "$PLUGINSDIR/x.dll" }, { name: "..\\..\\evil.exe" },
  ], ["$INSTDIR.new", "Helpers"]);
  assert.deepEqual(picked.map((item) => item.segments.join("/")), ["a.exe", "sub/c.dll"]);
  assert.deepEqual(picked.map((item) => item.name), ["$INSTDIR.new/Helpers/a.exe", "$instdir.NEW/helpers/sub/c.dll"]);

  const subtree = ["$INSTDIR.new"];
  const refused = (members, label) => assert.throws(() => selectPayloadMembers(members, subtree), { code: "INSTALLED_QA_PAYLOAD_MEMBER" }, label);
  for (const name of [
    "$INSTDIR.new/../x.exe", "$INSTDIR.new/a/../../x.exe", "$INSTDIR.new/./x.exe", "$INSTDIR.new//x.exe", "$INSTDIR.new\\a/b.exe", "$INSTDIR.new/C:/x.exe",
    "$INSTDIR.new/a.exe:stream", "$INSTDIR.new/*.exe", "$INSTDIR.new/x?.exe", "$INSTDIR.new/CON.txt", "$INSTDIR.new/aux", "$INSTDIR.new/trail.",
    "$INSTDIR.new/sp ace /x.exe", "$INSTDIR.new/@list", "$INSTDIR.new/\\\\server\\share",
  ]) refused([{ name: "$INSTDIR.new/ok.exe" }, { name }], name);
  refused([{ name: "$INSTDIR.new/A.exe" }, { name: "$INSTDIR.new/a.exe" }], "case collision");
  refused([{ name: "$INSTDIR.new/a.exe" }, { name: "$INSTDIR.new/a.exe" }], "duplicate");
  refused([{ name: "$INSTDIR.new/\u00e9.txt" }, { name: "$INSTDIR.new/e\u0301.txt" }], "normalization collision");
  refused([{ name: "$INSTDIR.new/x" }, { name: "$INSTDIR.new/x/y.exe" }], "file then folder");
  refused([{ name: "$INSTDIR.new/x/y.exe" }, { name: "$INSTDIR.new/X" }], "folder then file");
});

function windowsFixture(root, { members } = {}) {
  const local = path.join(root, "local");
  const programs = path.join(local, "Programs");
  const sealedDir = path.join(root, "sealed");
  fs.mkdirSync(path.join(programs, "Existing"), { recursive: true });
  fs.writeFileSync(path.join(programs, "Existing", "keep.exe"), "existing install");
  fs.mkdirSync(sealedDir);
  fs.mkdirSync(path.join(root, "tmp"));
  const installerBytes = Buffer.from("sealed nsis installer");
  fs.writeFileSync(path.join(sealedDir, "Prana-setup.exe"), installerBytes);
  const payload = new Map(members ?? [
    ["$INSTDIR.new/pulse-hub.exe", exe("hub")], ["$INSTDIR.new/sidecar.exe", exe("side")], ["$INSTDIR.new/uninstall.exe", exe("remove")],
    ["$INSTDIR.new/Helpers/Pulse.exe", exe("helper")], ["$INSTDIR.new/resources/a.txt", Buffer.from("text")],
    ["$INSTDIR/old.exe", exe("old")], ["$INSTDIR.new2/evil.exe", exe("evil")], ["$PLUGINSDIR/x.dll", Buffer.from("plugin")],
  ]);
  const extracted = [];
  const nsis = {
    list: () => [...payload.keys()].map((name) => ({ name, sizeBytes: payload.get(name).length })),
    extract: (installer, name, options) => { extracted.push(name); assert.equal(options.exactMember, true); return { name: path.posix.basename(name), bytes: payload.get(name) }; },
  };
  const env = { LOCALAPPDATA: local, HOME: root, USERPROFILE: root, APPDATA: path.join(root, "roaming") };
  const spawn = () => { throw new Error("no installer, uninstaller or app may run in payload-copy mode"); };
  const manifest = { files: [{ name: "Prana-setup.exe", sha256: sha256(installerBytes) }] };
  const deps = { spawn, env, hostPlatform: "win32", tmpdir: path.join(root, "tmp"), nsis, log: () => {} };
  return { programs, sealedDir, manifest, deps, extracted };
}

test("Windows: the sealed payload is copied, never installed, and the runner is bound to the exact candidate", () => withTmp((tmp, sub) => {
  const fx = windowsFixture(sub("run"));
  const payloadCopy = parsePayloadCopyConfig({ payloadCopy: PRANA });
  const opened = prepareInstalledArtifacts({ sealedDir: fx.sealedDir, manifest: fx.manifest, platform: "win", payloadCopy, deps: fx.deps });
  try {
    assert.equal(opened.kind, "nsis-payload");
    assert.deepEqual([...fx.extracted].sort(), ["$INSTDIR.new/Helpers/Pulse.exe", "$INSTDIR.new/pulse-hub.exe", "$INSTDIR.new/resources/a.txt", "$INSTDIR.new/sidecar.exe", "$INSTDIR.new/uninstall.exe"]);
    const stage = path.dirname(opened.installedDir);
    assert.equal(path.dirname(stage), fx.programs);
    assert.ok(path.basename(stage).startsWith(PAYLOAD_STAGE_PREFIX));
    assert.equal(opened.installedApp, path.join(opened.installedDir, "pulse-hub.exe"));
    assert.equal(opened.env.RIGHTKIT_QA_APP_BINARY, opened.installedApp);
    assert.equal(opened.env.RIGHTKIT_QA_UI_BINARY, opened.installedApp);
    assert.equal(opened.env.RIGHT_RELEASE_QA_INSTALLED_APP, opened.installedApp);
    assert.equal(opened.env.RIGHT_RELEASE_QA_INSTALLED_DIR, opened.installedDir);
    assert.deepEqual(opened.sealed, [{ name: "pulse-hub.exe", sha256: sha256(exe("hub")) }, { name: "sidecar.exe", sha256: sha256(exe("side")) }]);
    assert.deepEqual(opened.hashExecutables(), opened.sealed);
    assert.equal(opened.artifactSha256, fx.manifest.files[0].sha256);
    assert.equal(fs.readFileSync(path.join(opened.installedDir, "Helpers", "Pulse.exe")).toString(), exe("helper").toString());
    assert.equal(fs.existsSync(path.join(opened.installedDir, "evil.exe")), false);
    fs.writeFileSync(path.join(opened.installedDir, "pulse-hub.exe"), exe("tampered"));
    assert.notDeepEqual(opened.hashExecutables(), opened.sealed, "a change after staging shows in the after hash");
  } finally { opened.cleanup(); }
  assert.deepEqual(stagesIn(fx.programs), [], "only the per-run folder is removed");
  assert.equal(fs.readFileSync(path.join(fx.programs, "Existing", "keep.exe"), "utf8"), "existing install");
  assert.equal(fs.existsSync(opened.qaRoot), false);
}));

test("Windows: a bad member, a missing entry or a changed installer stages nothing", () => withTmp((tmp, sub) => {
  const payloadCopy = parsePayloadCopyConfig({ payloadCopy: PRANA });
  const attempt = (fx, option = payloadCopy) => prepareInstalledArtifacts({ sealedDir: fx.sealedDir, manifest: fx.manifest, platform: "win", payloadCopy: option, deps: fx.deps });

  const traversal = windowsFixture(sub("traversal"), { members: [["$INSTDIR.new/pulse-hub.exe", exe("hub")], ["$INSTDIR.new/../../x.exe", exe("x")]] });
  assert.throws(() => attempt(traversal), { code: "INSTALLED_QA_PAYLOAD_MEMBER" });
  assert.deepEqual(traversal.extracted, [], "nothing is extracted once a member is refused");
  assert.deepEqual(stagesIn(traversal.programs), []);

  const collision = windowsFixture(sub("collision"), { members: [["$INSTDIR.new/pulse-hub.exe", exe("hub")], ["$INSTDIR.new/Pulse-Hub.exe", exe("other")]] });
  assert.throws(() => attempt(collision), { code: "INSTALLED_QA_PAYLOAD_MEMBER" });

  const missing = windowsFixture(sub("missing"), { members: [["$INSTDIR.new/sidecar.exe", exe("side")]] });
  assert.throws(() => attempt(missing), { code: "INSTALLED_QA_PAYLOAD_ENTRY" });
  assert.deepEqual(stagesIn(missing.programs), []);

  const changed = windowsFixture(sub("changed"));
  fs.writeFileSync(path.join(changed.sealedDir, "Prana-setup.exe"), "swapped after sealing");
  assert.throws(() => attempt(changed), { code: "INSTALLED_QA_PAYLOAD_HASH" });
  assert.deepEqual(changed.extracted, []);
  assert.deepEqual(stagesIn(changed.programs), []);

  const notExe = windowsFixture(sub("not-exe"), { members: [["$INSTDIR.new/pulse-hub.exe", Buffer.from("not an executable")]] });
  assert.throws(() => attempt(notExe), { code: "INSTALLED_QA_PAYLOAD_ENTRY" });
  assert.deepEqual(stagesIn(notExe.programs), [], "a refusal after staging removes the run folder");

  const both = windowsFixture(sub("both"));
  assert.throws(() => prepareInstalledArtifacts({ sealedDir: both.sealedDir, manifest: both.manifest, platform: "win", installDir: path.join(tmp, "elsewhere"), payloadCopy, deps: both.deps }), { code: "INSTALLED_QA_INSTALL_DIR" });
  assert.throws(() => attempt(both, { ...payloadCopy }), { code: "INSTALLED_QA_PAYLOAD_CONFIG" }, "an option that did not come from the parser is refused");
  assert.deepEqual(stagesIn(both.programs), []);
}));

test("the legacy Windows path still refuses to run the installer outside a throwaway host", () => withTmp((tmp, sub) => {
  const fx = windowsFixture(sub("legacy"));
  assert.throws(() => prepareInstalledArtifacts({ sealedDir: fx.sealedDir, manifest: fx.manifest, platform: "win", deps: { ...fx.deps, env: {} } }), { code: "INSTALLED_QA_INSTALL_NOT_ALLOWED" });
}));

// failSignatureCall: the 1-based codesign call that reports an invalid signature (0 = none).
function macFixture(root, { nestedName = "pulse-hub", failSignatureCall = 0 } = {}) {
  const home = path.join(root, "home");
  const applications = path.join(home, "Applications");
  fs.mkdirSync(path.join(applications, "Existing.app"), { recursive: true });
  const sealedDir = path.join(root, "sealed");
  fs.mkdirSync(sealedDir);
  fs.mkdirSync(path.join(root, "tmp"));
  const dmgBytes = Buffer.from("sealed dmg");
  fs.writeFileSync(path.join(sealedDir, "Prana.dmg"), dmgBytes);
  const app = path.join(root, "mount", "Prana.app");
  fs.mkdirSync(path.join(app, "Contents", "MacOS"), { recursive: true });
  fs.mkdirSync(path.join(app, "Contents", "Helpers", "Pulse.app", "Contents", "MacOS"), { recursive: true });
  fs.writeFileSync(path.join(app, "Contents", "MacOS", "prana"), macho("app"), { mode: 0o755 });
  fs.writeFileSync(path.join(app, "Contents", "MacOS", "main"), macho("main"), { mode: 0o755 });
  fs.writeFileSync(path.join(app, "Contents", "Helpers", "Pulse.app", "Contents", "MacOS", nestedName), macho("hub"), { mode: 0o755 });
  const calls = { codesign: [], ditto: [], detached: 0, spawned: [], mounted: 0 };
  const spawn = (command, args) => {
    calls.spawned.push(command);
    if (command === "/usr/bin/codesign") {
      calls.codesign.push(args.at(-1));
      return calls.codesign.length === failSignatureCall ? { status: 1, stderr: "invalid signature" } : { status: 0 };
    }
    if (command === "/usr/bin/ditto") { calls.ditto.push(args); fs.cpSync(args[0], args[1], { recursive: true, verbatimSymlinks: true }); return { status: 0 }; }
    throw new Error(`unexpected command ${command}`);
  };
  const host = { hashAppExecutables, mountDmg: () => { calls.mounted += 1; return { installedApp: app, installedDir: path.dirname(app), cleanup: () => { calls.detached += 1; } }; } };
  const env = { HOME: home, USERPROFILE: home };
  const common = { sealedDir, name: "Prana.dmg", artifactSha256: sha256(dmgBytes), platform: "mac", hostPlatform: "darwin", tmpdir: path.join(root, "tmp"), env, spawn, log: () => {}, host };
  return { applications, calls, common, app, sealedDir };
}

test("macOS: the mounted app is verified, copied with ditto, detached, and the nested hub is hashed beside Contents/MacOS", () => withTmp((tmp, sub) => {
  const fx = macFixture(sub("run"));
  const copy = preparePayloadCopy({ ...fx.common, payloadCopy: parsePayloadCopyConfig({ payloadCopy: PRANA }) });
  try {
    assert.equal(copy.kind, "dmg-payload");
    assert.equal(path.dirname(copy.installedDir), fx.applications);
    assert.equal(copy.installedApp, path.join(copy.installedDir, "Prana.app"));
    assert.equal(copy.binary, path.join(copy.installedApp, "Contents", "Helpers", "Pulse.app", "Contents", "MacOS", "pulse-hub"));
    assert.deepEqual(copy.sealed.map((item) => item.name), ["Helpers/Pulse.app/Contents/MacOS/pulse-hub", "main", "prana", "pulse-hub"]);
    assert.equal(copy.sealed.find((item) => item.name === "pulse-hub").sha256, sha256(macho("hub")));
    assert.deepEqual(copy.hashExecutables(), copy.sealed);
    assert.deepEqual(fx.calls.codesign, [fx.app, copy.installedApp], "both the sealed app and the copy are verified");
    assert.equal(fx.calls.detached, 1, "the mount is gone once the copy is verified");
    assert.deepEqual([...new Set(fx.calls.spawned)].sort(), ["/usr/bin/codesign", "/usr/bin/ditto"]);
    fs.writeFileSync(copy.binary, macho("tampered"));
    assert.notDeepEqual(copy.hashExecutables(), copy.sealed, "a change to the nested hub shows in the after hash");
    fs.writeFileSync(copy.binary, Buffer.from("no longer a Mach-O file"));
    assert.throws(() => copy.hashExecutables(), { code: "INSTALLED_QA_PAYLOAD_ENTRY" }, "an entry that stops being a binary is refused, not hashed");
  } finally { copy.cleanup(); }
  assert.deepEqual(stagesIn(fx.applications), []);
  assert.equal(fs.existsSync(path.join(fx.applications, "Existing.app")), true);
  assert.equal(fx.calls.detached, 1, "cleanup does not detach twice");
}));

test("macOS: an executable already in Contents/MacOS needs no extra entry", () => withTmp((tmp, sub) => {
  const fx = macFixture(sub("run"));
  const copy = preparePayloadCopy({ ...fx.common, payloadCopy: parsePayloadCopyConfig({ payloadCopy: { macExecutable: "Contents/MacOS/main" } }) });
  try {
    assert.deepEqual(copy.sealed.map((item) => item.name), ["main", "prana", "Helpers/Pulse.app/Contents/MacOS/pulse-hub"]);
    assert.equal(copy.binary, path.join(copy.installedApp, "Contents", "MacOS", "main"));
  } finally { copy.cleanup(); }
}));

test("macOS: an ambiguous nested name, a bad signature or a missing entry detaches and removes the run folder", () => withTmp((tmp, sub) => {
  const option = (macExecutable) => parsePayloadCopyConfig({ payloadCopy: { macExecutable } });

  const ambiguous = macFixture(sub("ambiguous"), { nestedName: "main" });
  assert.throws(() => preparePayloadCopy({ ...ambiguous.common, payloadCopy: option("Contents/Helpers/Pulse.app/Contents/MacOS/main") }), { code: "INSTALLED_QA_PAYLOAD_HASH" });
  assert.equal(ambiguous.calls.detached, 1);
  assert.deepEqual(stagesIn(ambiguous.applications), []);

  const unsigned = macFixture(sub("unsigned"), { failSignatureCall: 1 });
  assert.throws(() => preparePayloadCopy({ ...unsigned.common, payloadCopy: parsePayloadCopyConfig({ payloadCopy: PRANA }) }), { code: "INSTALLED_QA_PAYLOAD_SIGNATURE" });
  assert.equal(unsigned.calls.ditto.length, 0, "nothing is copied from an app whose signature does not verify");
  assert.equal(unsigned.calls.detached, 1);
  assert.deepEqual(stagesIn(unsigned.applications), []);

  const badCopy = macFixture(sub("bad-copy"), { failSignatureCall: 2 });
  assert.throws(() => preparePayloadCopy({ ...badCopy.common, payloadCopy: parsePayloadCopyConfig({ payloadCopy: PRANA }) }), { code: "INSTALLED_QA_PAYLOAD_SIGNATURE" });
  assert.equal(badCopy.calls.detached, 1);
  assert.deepEqual(stagesIn(badCopy.applications), []);

  const missing = macFixture(sub("missing"));
  assert.throws(() => preparePayloadCopy({ ...missing.common, payloadCopy: option("Contents/MacOS/absent") }), { code: "INSTALLED_QA_PAYLOAD_ENTRY" });
  assert.equal(missing.calls.detached, 1);
  assert.deepEqual(stagesIn(missing.applications), []);

  const changed = macFixture(sub("changed"));
  fs.writeFileSync(path.join(changed.sealedDir, "Prana.dmg"), "swapped after sealing");
  assert.throws(() => preparePayloadCopy({ ...changed.common, payloadCopy: parsePayloadCopyConfig({ payloadCopy: PRANA }) }), { code: "INSTALLED_QA_PAYLOAD_HASH" });
  assert.deepEqual(changed.calls.spawned, [], "a changed DMG is refused before anything is mounted or run");
  assert.equal(changed.calls.mounted, 0);
}));

test("macOS: an entry reached through a linked folder is refused", () => withTmp((tmp, sub) => {
  const fx = macFixture(sub("run"));
  const nested = path.join(fx.app, "Contents", "Helpers", "Pulse.app");
  const elsewhere = path.join(sub("elsewhere"), "Pulse.app");
  fs.renameSync(nested, elsewhere);
  fs.symlinkSync(elsewhere, nested, "junction");
  assert.throws(() => preparePayloadCopy({ ...fx.common, payloadCopy: parsePayloadCopyConfig({ payloadCopy: PRANA }) }), { code: "INSTALLED_QA_PAYLOAD_ENTRY" });
  assert.equal(fx.calls.ditto.length, 0);
  assert.deepEqual(stagesIn(fx.applications), []);
}));
