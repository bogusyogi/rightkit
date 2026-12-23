import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { macCodesignArgs, parseSignManifest, signMacosEntries, validateCodesignIdentifier } from "./mac-sign-core.mjs";
import { hasNonDefaultSettings, matrixReceiptProblems, planMacSigning, validateMacSigningConfig } from "./mac-signing-matrix.mjs";

// Not run on Windows: macOS signing uses POSIX bundle paths.
const WINDOWS_SKIP = process.platform === "win32" ? "macOS signing uses POSIX bundle paths" : false;

const PLIST = '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict/></plist>\n';
const MACHO = Buffer.from("cffaedfe00000000", "hex");

// The Pulse bundle shape: app + three helpers + a sandboxed Finder extension + a framework.
function pulseFixture(t) {
  const root = realpathSync(mkdtempSync(path.join(os.tmpdir(), "rk-sign-matrix-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const put = (relative, bytes = MACHO) => { const file = path.join(root, relative); mkdirSync(path.dirname(file), { recursive: true }); writeFileSync(file, bytes); return file; };
  put("release/entitlements.plist", PLIST);
  put("mac/FinderExtension/PulseFinder.entitlements", PLIST);
  const app = path.join(root, "dist/Pulse.app");
  put("dist/Pulse.app/Contents/Info.plist", '<plist><dict><key>CFBundleExecutable</key><string>Pulse</string></dict></plist>');
  put("dist/Pulse.app/Contents/MacOS/Pulse");
  for (const helper of ["PulseHelper", "pulse-elevate", "smartctl"]) put(`dist/Pulse.app/Contents/Helpers/${helper}`);
  put("dist/Pulse.app/Contents/PlugIns/PulseFinder.appex/Contents/Info.plist", PLIST);
  put("dist/Pulse.app/Contents/PlugIns/PulseFinder.appex/Contents/MacOS/PulseFinder");
  put("dist/Pulse.app/Contents/Frameworks/Core.framework/Versions/A/Core");
  return { root, app, put };
}

const pulseSign = () => ({
  prePackageFiles: [{ file: "dist/Pulse.app", entitlements: "release/entitlements.plist", hardenedRuntime: true }],
  nestedCode: {
    "Contents/Helpers/PulseHelper": { hardenedRuntime: true },
    "Contents/Helpers/pulse-elevate": { hardenedRuntime: true },
    "Contents/Helpers/smartctl": { hardenedRuntime: true },
    "Contents/PlugIns/PulseFinder.appex": { hardenedRuntime: true, entitlements: "mac/FinderExtension/PulseFinder.entitlements" },
  },
});

test("string-only prePackageFiles validate unchanged and carry no settings", (t) => {
  const f = pulseFixture(t);
  const { entries, nestedCode } = validateMacSigningConfig({ prePackageFiles: ["dist/Pulse.app", "dist/tool"] }, { root: f.root });
  assert.deepEqual(entries, [{ file: "dist/Pulse.app", options: [] }, { file: "dist/tool", options: [] }]);
  assert.deepEqual(nestedCode, []);
  assert.equal(entries.some(hasNonDefaultSettings), false);
});

test("the Pulse matrix validates and resolves entitlement paths", (t) => {
  const f = pulseFixture(t);
  const { entries, nestedCode } = validateMacSigningConfig(pulseSign(), { root: f.root });
  assert.equal(entries[0].entitlements, path.join(f.root, "release/entitlements.plist"));
  assert.equal(nestedCode.length, 4);
  assert.equal(nestedCode.find((item) => item.key.endsWith(".appex")).entitlements, path.join(f.root, "mac/FinderExtension/PulseFinder.entitlements"));
});

const bad = (t, sign, pattern) => {
  const f = pulseFixture(t);
  assert.throws(() => validateMacSigningConfig(sign, { root: f.root }), (error) => { assert.equal(error.code, "MAC_SIGN_CONFIG_INVALID"); assert.match(error.message, pattern); return true; });
};

test("missing entitlement files fail early, for entries and nested code", (t) => {
  bad(t, { prePackageFiles: [{ file: "dist/Pulse.app", entitlements: "release/missing.plist" }] }, /prePackageFiles\[0\]\.entitlements file not found: release\/missing\.plist/);
  bad(t, { prePackageFiles: ["dist/Pulse.app"], nestedCode: { "Contents/Helpers/x": { entitlements: "nope.plist" } } }, /nestedCode\["Contents\/Helpers\/x"\]\.entitlements file not found/);
});

test("entitlements must be a plist inside the config directory", (t) => {
  const f = pulseFixture(t);
  f.put("release/not-a-plist.json", "{}");
  assert.throws(() => validateMacSigningConfig({ prePackageFiles: [{ file: "a.app", entitlements: "release/not-a-plist.json" }] }, { root: f.root }), /not a property list/);
  assert.throws(() => validateMacSigningConfig({ prePackageFiles: [{ file: "a.app", entitlements: "../outside.plist" }] }, { root: f.root }), /inside the release config directory/);
  assert.throws(() => validateMacSigningConfig({ prePackageFiles: [{ file: "a.app", entitlements: "/etc/x.plist" }] }, { root: f.root }), /relative to the release config directory/);
});

test("entry shape errors are reported together", (t) => {
  bad(t, { prePackageFiles: [42, { file: "" }, { file: "a", mystery: 1 }, "a", { file: "a" }] }, /prePackageFiles\[0\] must be a path string[\s\S]*file must be a non-empty[\s\S]*unknown key "mystery"[\s\S]*duplicate signing entry a/);
  bad(t, { prePackageFiles: [{ file: "a.app", hardenedRuntime: "yes" }] }, /hardenedRuntime must be a boolean/);
  bad(t, { prePackageFiles: [{ file: "a.app", hardenedRuntime: false }] }, /hardenedRuntime: false is not allowed[\s\S]*notarization/);
  bad(t, { prePackageFiles: [{ file: "a.app", options: ["library", "bogus", "library"] }] }, /unsupported codesign option "bogus"[\s\S]*duplicate option "library"/);
  bad(t, { prePackageFiles: [{ file: "a.app", options: "runtime" }] }, /options must be an array/);
  bad(t, { prePackageFiles: [] }, /non-empty array/);
});

test("nestedCode keys must be bundle-relative Contents/ paths and need exactly one .app entry", (t) => {
  for (const key of ["/abs/x", "../x", "Contents/../x", "Contents/x/", "Contents//x", "Resources/x", "Contents", "Contents\\x", ""]) {
    bad(t, { prePackageFiles: ["a.app"], nestedCode: { [key]: {} } }, /key must/);
  }
  bad(t, { prePackageFiles: ["tool"], nestedCode: { "Contents/Helpers/x": {} } }, /exactly one \.app entry[\s\S]*found 0/);
  bad(t, { prePackageFiles: ["a.app", "b.app"], nestedCode: { "Contents/Helpers/x": {} } }, /exactly one \.app entry[\s\S]*found 2/);
  bad(t, { prePackageFiles: ["a.app"], nestedCode: [] }, /must be an object/);
  bad(t, { prePackageFiles: ["a.app"], nestedCode: { "Contents/Helpers/x": { file: "y" } } }, /unknown key "file"/);
  bad(t, { prePackageFiles: ["a.app"], nestedCode: { "Contents/Helpers/x": "runtime" } }, /must be an object/);
});

test("plan signs nested code deepest first, matrix items interleaved, then the app entry", { skip: WINDOWS_SKIP }, (t) => {
  const f = pulseFixture(t);
  const { entries, nestedCode } = validateMacSigningConfig(pulseSign(), { root: f.root });
  const plan = planMacSigning({ entries: entries.map((entry) => ({ ...entry, file: path.join(f.root, entry.file) })), nestedCode });
  const rel = (file) => path.relative(f.app, file);
  assert.deepEqual(plan.nested.map((item) => rel(item.file)), [
    "Contents/Frameworks/Core.framework/Versions/A/Core",
    "Contents/PlugIns/PulseFinder.appex/Contents/MacOS/PulseFinder",
    "Contents/Frameworks/Core.framework",
    "Contents/Helpers/pulse-elevate", // same depth: locale order, identical to the legacy discovery order
    "Contents/Helpers/PulseHelper",
    "Contents/Helpers/smartctl",
    "Contents/PlugIns/PulseFinder.appex",
  ]);
  const finder = plan.nested.find((item) => item.file.endsWith("PulseFinder.appex"));
  assert.equal(finder.entitlements, path.join(f.root, "mac/FinderExtension/PulseFinder.entitlements"));
  assert.equal(plan.nested.filter((item) => item.entitlements).length, 1);
  assert.deepEqual(plan.top.map((item) => rel(item.file)), [""]);
  assert.equal(plan.top[0].entitlements, path.join(f.root, "release/entitlements.plist"));
});

test("plan without nestedCode is the legacy discovery with default settings", (t) => {
  const f = pulseFixture(t);
  const plan = planMacSigning({ entries: [{ file: f.app, options: [] }] });
  assert.ok(plan.nested.length >= 6);
  assert.equal(plan.nested.some(hasNonDefaultSettings), false);
});

test("plan adds a nestedCode path discovery does not find, and orders it by depth", { skip: WINDOWS_SKIP }, (t) => {
  const f = pulseFixture(t);
  f.put("dist/Pulse.app/Contents/Resources/a/b/c/d/script.sh", "#!/bin/sh\n");
  const sign = { prePackageFiles: ["dist/Pulse.app"], nestedCode: { "Contents/Resources/a/b/c/d/script.sh": { options: ["library"] } } };
  const { entries, nestedCode } = validateMacSigningConfig(sign, { root: f.root });
  const plan = planMacSigning({ entries: entries.map((entry) => ({ ...entry, file: path.join(f.root, entry.file) })), nestedCode });
  assert.equal(path.relative(f.app, plan.nested[0].file), "Contents/Resources/a/b/c/d/script.sh");
  assert.deepEqual(plan.nested[0].options, ["library"]);
});

test("plan fails before signing for missing, symlinked, escaping or main-executable nestedCode paths", (t) => {
  const f = pulseFixture(t);
  const run = (key) => {
    const { entries, nestedCode } = validateMacSigningConfig({ prePackageFiles: ["dist/Pulse.app"], nestedCode: { [key]: {} } }, { root: f.root });
    return () => planMacSigning({ entries: entries.map((entry) => ({ ...entry, file: path.join(f.root, entry.file) })), nestedCode });
  };
  assert.throws(run("Contents/Helpers/ghost"), /not found inside/);
  assert.throws(run("Contents/MacOS/Pulse"), /main executable is signed with the bundle/);
  symlinkSync(path.join(f.root, "release"), path.join(f.app, "Contents/Helpers/link"));
  assert.throws(run("Contents/Helpers/link"), /symlinks cannot be signed/);
  symlinkSync(path.join(f.root, "release"), path.join(f.app, "Contents/Resources-link"));
  assert.throws(run("Contents/Resources-link/entitlements.plist"), /resolves outside the bundle/);
});

test("fake signer receives codesign invocations inside-out with the matrix applied", { skip: WINDOWS_SKIP }, (t) => {
  const f = pulseFixture(t);
  const { entries, nestedCode } = validateMacSigningConfig(pulseSign(), { root: f.root });
  const plan = planMacSigning({ entries: entries.map((entry) => ({ ...entry, file: path.join(f.root, entry.file) })), nestedCode });
  const identity = "Developer ID Application: Fake (TEAM123456)";
  const all = [...plan.nested, ...plan.top];
  const signs = all.map((entry) => macCodesignArgs({ ...entry, identity }));
  const order = signs.map((args) => path.relative(f.app, args.at(-1)));
  assert.equal(order.at(-1), "", "the app is signed last");
  assert.ok(order.indexOf("Contents/PlugIns/PulseFinder.appex/Contents/MacOS/PulseFinder") < order.indexOf("Contents/PlugIns/PulseFinder.appex"));
  assert.ok(order.indexOf("Contents/Frameworks/Core.framework/Versions/A/Core") < order.indexOf("Contents/Frameworks/Core.framework"));
  // Helpers: hardened runtime, no entitlements. Appex: its own entitlements. App: the app entitlements.
  const helper = signs.find((args) => args.at(-1).endsWith("Helpers/smartctl"));
  assert.deepEqual(helper, ["--force", "--options", "runtime", "--timestamp", "--sign", identity, helper.at(-1)]);
  const appex = signs.find((args) => args.at(-1).endsWith("PulseFinder.appex"));
  assert.deepEqual(appex.slice(0, 6), ["--force", "--options", "runtime", "--timestamp", "--sign", identity]);
  assert.deepEqual(appex.slice(6, 8), ["--entitlements", path.join(f.root, "mac/FinderExtension/PulseFinder.entitlements")]);
  assert.deepEqual(signs.at(-1).slice(6, 8), ["--entitlements", path.join(f.root, "release/entitlements.plist")]);
  assert.equal(signs.filter((args) => args.includes("--entitlements")).length, 2, "only the app and the appex carry entitlements");

  // The signer itself, over the entries with no signed policy to read back from a real signature (c9b4185c6).
  const bare = plan.nested.filter((entry) => !entry.entitlements && !entry.file.endsWith(".app"));
  assert.ok(bare.length >= 5);
  const calls = [];
  const inspect = (cmd, args) => {
    calls.push([cmd, ...args]);
    return args[0] === "--verify" ? "valid on disk\nsatisfies its designated requirement" : `Authority=${identity}\nTimestamp=Oct 11 2026`;
  };
  const records = signMacosEntries(bare, {
    identity, signOne: (args) => { calls.push(["codesign", ...args]); return { status: 0 }; }, inspect,
    evidence: () => ({ sha256: "0".repeat(64), sizeBytes: 0 }), hashFile: () => "e".repeat(64),
  });
  assert.deepEqual(calls.filter((call) => call[1] === "--force").map((call) => call.slice(1)), bare.map((entry) => macCodesignArgs({ ...entry, identity })));
  // Each sign is followed by its verify + display before the next sign starts.
  assert.deepEqual(calls.slice(0, 4).map((call) => call[1]), ["--force", "--verify", "-dvv", "--force"]);
  assert.deepEqual(matrixReceiptProblems(records, bare, () => "e".repeat(64)), []);
  // A receipt whose entitlements digest differs from the planned file is a problem.
  const finder = plan.nested.find((entry) => entry.entitlements);
  const receipt = [{ file: finder.file, codesignOptions: "runtime", entitlements: { file: finder.entitlements, sha256: "e".repeat(64) } }];
  assert.deepEqual(matrixReceiptProblems(receipt, [finder], () => "e".repeat(64)), []);
  assert.match(matrixReceiptProblems(receipt, [finder], () => "f".repeat(64)).join("\n"), /entitlements digest does not match/);
});

test("a failing codesign or verification stops the sequence", () => {
  const entries = [{ file: "/a", options: [] }, { file: "/b", options: [] }];
  const signed = [];
  assert.throws(() => signMacosEntries(entries, { identity: "id", signOne: (args) => { signed.push(args.at(-1)); return { status: 1, stderr: "boom" }; }, inspect: () => "", evidence: () => ({}) }), /codesign failed: boom/);
  assert.deepEqual(signed, ["/a"]);
  assert.throws(() => signMacosEntries(entries, { identity: "id", signOne: () => ({ status: 0 }), inspect: (cmd, args) => (args[0] === "--verify" ? "invalid" : ""), evidence: () => ({}) }), /strict codesign verification failed for \/a/);
});

test("codesign argv: defaults are the historical form; options extend runtime", { skip: WINDOWS_SKIP }, () => {
  assert.deepEqual(macCodesignArgs({ file: "/x", identity: "id" }), ["--force", "--options", "runtime", "--timestamp", "--sign", "id", "/x"]);
  assert.deepEqual(macCodesignArgs({ file: "/x", identity: "id", options: ["library", "runtime"], entitlements: "/e.plist" }),
    ["--force", "--options", "runtime,library", "--timestamp", "--sign", "id", "--entitlements", "/e.plist", "/x"]);
});

test("codesign argv: an identifier adds --identifier between --timestamp and --sign; absent changes nothing", { skip: WINDOWS_SKIP }, () => {
  assert.deepEqual(macCodesignArgs({ file: "/x", identity: "id", identifier: "app.example.engine" }),
    ["--force", "--options", "runtime", "--timestamp", "--identifier", "app.example.engine", "--sign", "id", "/x"]);
  assert.deepEqual(macCodesignArgs({ file: "/x", identity: "id", identifier: "app.example", entitlements: "/e.plist", options: ["library"] }),
    ["--force", "--options", "runtime,library", "--timestamp", "--identifier", "app.example", "--sign", "id", "--entitlements", "/e.plist", "/x"]);
  assert.deepEqual(macCodesignArgs({ file: "/x", identity: "id", identifier: undefined }), macCodesignArgs({ file: "/x", identity: "id" }));
});

test("codesign identifier validation refuses spaces, a leading dash and other characters", () => {
  assert.equal(validateCodesignIdentifier("app.example.runtime.Contents.Resources-x"), "app.example.runtime.Contents.Resources-x");
  for (const bad of ["", "-flag", "has space", "a/b", "a_b", "--sign", "é.app", 7, null]) {
    assert.throws(() => validateCodesignIdentifier(bad), (error) => error.code === "MAC_SIGN_IDENTIFIER_INVALID", String(bad));
    if (typeof bad === "string") assert.throws(() => macCodesignArgs({ file: "/x", identity: "id", identifier: bad }), /codesign identifier/);
  }
  assert.throws(() => parseSignManifest(JSON.stringify({ schema: 1, entries: [{ file: "/a", identifier: "bad id" }] })), /identifier must be/);
  assert.equal(parseSignManifest(JSON.stringify({ schema: 1, entries: [{ file: "/a", identifier: "app.a" }] }))[0].identifier, "app.a");
});

test("signMacosEntries applies a bundle-relative identifier map or matcher, and refuses an invalid one before signing", () => {
  const identity = "Developer ID Application: Fake (TEAM123456)";
  // Disk images: an identifier on them needs no policy read back from a real signature (c9b4185c6).
  const bundle = "/b/App.dmg";
  const entries = [{ file: `${bundle}/engine.dmg`, options: [] }, { file: `${bundle}/other.dmg`, options: [] }, { file: bundle, options: [] }];
  const run = (extra) => {
    const calls = [];
    const inspect = (cmd, args) => (args[0] === "--verify" ? "valid on disk\nsatisfies its designated requirement"
      : `Authority=${identity}\nIdentifier=${calls.find((c) => c.at(-1) === args[1])?.[calls.find((c) => c.at(-1) === args[1]).indexOf("--identifier") + 1]}\nTimestamp=now`);
    const records = signMacosEntries(entries, { identity, signOne: (args) => { calls.push(args); return { status: 0 }; }, inspect, evidence: () => ({}), ...extra });
    return { calls, records };
  };
  const mapped = run({ bundle, identifiers: { "engine.dmg": "app.example.engine", ".": "app.example" } });
  assert.deepEqual(mapped.calls[0], ["--force", "--options", "runtime", "--timestamp", "--identifier", "app.example.engine", "--sign", identity, entries[0].file]);
  assert.deepEqual(mapped.calls[1], ["--force", "--options", "runtime", "--timestamp", "--sign", identity, entries[1].file]);
  assert.deepEqual(mapped.calls[2], ["--force", "--options", "runtime", "--timestamp", "--identifier", "app.example", "--sign", identity, bundle]);
  assert.equal(mapped.records[0].identifier, "app.example.engine");
  assert.equal("identifier" in mapped.records[1], false);
  const matched = run({ bundle, identifiers: (relative) => (relative === "engine.dmg" ? "app.example.engine" : undefined) });
  assert.deepEqual(matched.calls[0].slice(4, 6), ["--identifier", "app.example.engine"]);
  assert.equal(matched.calls.filter((call) => call.includes("--identifier")).length, 1);
  const signed = [];
  assert.throws(() => signMacosEntries(entries, { identity, signOne: (args) => { signed.push(args); return { status: 0 }; }, inspect: () => "", evidence: () => ({}),
    bundle, identifiers: { "other.dmg": "bad id" } }), /identifier for other\.dmg/);
  assert.deepEqual(signed, [], "nothing is signed when an identifier is invalid");
  const noMap = run({});
  assert.ok(noMap.calls.every((call) => !call.includes("--identifier")));
});

test("manifest parsing validates entries", () => {
  const ok = parseSignManifest(JSON.stringify({ schema: 1, entries: [{ file: "/a", entitlements: "/e.plist", options: ["kill"] }, { file: "/b" }] }));
  assert.deepEqual(ok, [{ file: "/a", entitlements: "/e.plist", hardenedRuntime: true, options: ["kill"] }, { file: "/b", hardenedRuntime: true, options: [] }]);
  assert.throws(() => parseSignManifest("{"), /not valid JSON/);
  assert.throws(() => parseSignManifest(JSON.stringify({ schema: 2, entries: [] })), /must be \{ schema: 1/);
  assert.throws(() => parseSignManifest(JSON.stringify({ schema: 1, entries: [{ file: "rel" }] })), /absolute path/);
  assert.throws(() => parseSignManifest(JSON.stringify({ schema: 1, entries: [{ file: "/a", options: ["--sign"] }] })), /codesign option names/);
});

test("a per-file identifier is validated, carried through the plan and checked against the receipt", (t) => {
  const f = pulseFixture(t);
  f.put("dist/legion-hook");
  const sign = { prePackageFiles: [{ file: "dist/legion-hook", identifier: "com.orthic.legion-hook" }, { file: "dist/Pulse.app", entitlements: "release/entitlements.plist" }],
    nestedCode: { "Contents/Helpers/PulseHelper": { identifier: "com.orthic.pulse.helper" } } };
  const { entries, nestedCode } = validateMacSigningConfig(sign, { root: f.root });
  assert.equal(entries[0].identifier, "com.orthic.legion-hook");
  assert.equal(hasNonDefaultSettings(entries[0]), true, "an identifier alone is a non-default setting, so it goes in the manifest");
  assert.equal(nestedCode[0].identifier, "com.orthic.pulse.helper");
  const abs = entries.map((entry) => ({ ...entry, file: path.join(f.root, entry.file) }));
  const { nested } = planMacSigning({ entries: abs, nestedCode });
  assert.equal(nested.find((item) => item.file.endsWith("PulseHelper")).identifier, "com.orthic.pulse.helper");
  const receipt = [{ file: abs[0].file, codesignOptions: "runtime", identifier: "com.orthic.legion-hook" }, { file: abs[1].file, codesignOptions: "runtime", entitlements: { sha256: "h" } }];
  assert.deepEqual(matrixReceiptProblems(receipt, abs, () => "h"), []);
  assert.match(matrixReceiptProblems([{ ...receipt[0], identifier: "legion-hook-5f3c" }, receipt[1]], abs, () => "h").join("\n"), /signed with identifier legion-hook-5f3c, expected com\.orthic\.legion-hook/);
  bad(t, { prePackageFiles: [{ file: "dist/tool", identifier: "has space" }] }, /identifier must be 1-255 characters/);
});

// Per-path nested signing maps (sign.identifiers / identifierTemplate / per-path sign.entitlements) on the release path.
const absEntries = (f, entries) => entries.map((entry) => ({ ...entry, file: path.join(f.root, entry.file) }));

test("nothing declared: no nestedSigning, the resolver is never called, and the plan equals today's plan", { skip: WINDOWS_SKIP }, (t) => {
  const f = pulseFixture(t);
  for (const sign of [pulseSign(), { ...pulseSign(), entitlements: "release/entitlements.plist" }]) {
    const validated = validateMacSigningConfig(sign, { root: f.root });
    assert.equal("nestedSigning" in validated, false);
    const base = { entries: absEntries(f, validated.entries), nestedCode: validated.nestedCode };
    const before = planMacSigning(base);
    const after = planMacSigning({ ...base, nestedSigning: validated.nestedSigning, root: f.root, resolveSettings: () => assert.fail("resolver must not run") });
    assert.deepEqual(after, before);
    assert.equal(JSON.stringify(after), JSON.stringify(before));
  }
  const legacy = planMacSigning({ entries: [{ file: f.app, options: [] }] });
  assert.equal(legacy.nested.some(hasNonDefaultSettings), false);
});

test("declared maps give nested code an identifier and entitlements; explicit nestedCode wins per field", { skip: WINDOWS_SKIP }, (t) => {
  const f = pulseFixture(t);
  f.put("release/helper.entitlements", PLIST);
  f.put("dist/Pulse.app/Contents/Info.plist", "<plist><dict><key>CFBundleExecutable</key><string>Pulse</string><key>CFBundleIdentifier</key><string>com.example.pulse</string></dict></plist>");
  const sign = { ...pulseSign(), identifiers: { "Contents/Helpers/smartctl": "com.example.pulse.smartctl", "Contents/Helpers/*": "com.example.pulse.helper" },
    entitlements: { "Contents/Helpers/**": "release/helper.entitlements" }, identifierTemplate: "<bundleId>.runtime.<relpath>" };
  sign.nestedCode["Contents/Helpers/PulseHelper"] = { identifier: "com.example.explicit", entitlements: "release/entitlements.plist" };
  const validated = validateMacSigningConfig(sign, { root: f.root });
  assert.deepEqual(Object.keys(validated.nestedSigning).sort(), ["entitlements", "identifierTemplate", "identifiers"]);
  const plan = planMacSigning({ entries: absEntries(f, validated.entries), nestedCode: validated.nestedCode, nestedSigning: validated.nestedSigning, root: f.root });
  const byRel = (rel) => plan.nested.find((item) => path.relative(f.app, item.file) === rel);
  assert.equal(byRel("Contents/Helpers/smartctl").identifier, "com.example.pulse.smartctl");
  assert.equal(byRel("Contents/Helpers/smartctl").entitlements, path.join(f.root, "release/helper.entitlements"));
  assert.equal(byRel("Contents/Helpers/pulse-elevate").identifier, "com.example.pulse.helper");
  assert.equal(byRel("Contents/Helpers/PulseHelper").identifier, "com.example.explicit");
  assert.equal(byRel("Contents/Helpers/PulseHelper").entitlements, path.join(f.root, "release/entitlements.plist"));
  assert.equal(byRel("Contents/PlugIns/PulseFinder.appex").entitlements, path.join(f.root, "mac/FinderExtension/PulseFinder.entitlements"));
  assert.equal(plan.nested.filter((item) => item.identifier || item.entitlements).length >= 4, true);
  assert.equal(plan.top[0].identifier, undefined);
});

test("nested signing maps validate strictly", (t) => {
  const base = { prePackageFiles: ["dist/Pulse.app"] };
  bad(t, { ...base, identifiers: { "Contents/Helpers/x": "has space" } }, /sign\.identifiers\["Contents\/Helpers\/x"\] must be 1-255 characters/);
  bad(t, { ...base, identifiers: { "Contents/Helpers/x": "-flag" } }, /sign\.identifiers/);
  bad(t, { ...base, identifiers: { "Contents/Helpers/x": "a_b" } }, /sign\.identifiers/);
  bad(t, { ...base, identifiers: { "../x": "com.example.x" } }, /sign\.identifiers.*key must be a bundle-relative path/);
  bad(t, { ...base, identifiers: { "/abs/x": "com.example.x" } }, /key must be a bundle-relative path/);
  bad(t, { ...base, identifiers: [] }, /sign\.identifiers must be an object/);
  bad(t, { ...base, identifierTemplate: "<bundleId>.<nope>" }, /sign\.identifierTemplate/);
  bad(t, { ...base, identifierTemplate: "<bundleId>.runtime" }, /sign\.identifierTemplate/);
  bad(t, { ...base, identifierTemplate: "a b.<relpath>" }, /literal text/);
  bad(t, { ...base, entitlements: { "Contents/Helpers/x": "release/missing.plist" } }, /sign\.entitlements\["Contents\/Helpers\/x"\] entitlements file not found/);
  bad(t, { ...base, entitlements: { "Contents/Helpers/x": "../outside.plist" } }, /must stay inside the release config directory/);
  bad(t, { ...base, entitlements: { "Contents/Helpers/x": "/etc/x.plist" } }, /relative to the release config directory/);
  bad(t, { ...base, entitlements: { "Contents/Helpers/x": 5 } }, /non-empty path string/);
  bad(t, { prePackageFiles: ["tool"], identifiers: { "Contents/Helpers/x": "com.example.x" } }, /need a \.app entry/);
  const f = pulseFixture(t);
  f.put("release/not-a-plist.json", "{}");
  assert.throws(() => validateMacSigningConfig({ ...base, entitlements: { "Contents/Helpers/x": "release/not-a-plist.json" } }, { root: f.root }), /not a property list/);
});
