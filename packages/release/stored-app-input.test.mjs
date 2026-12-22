// The sign half's only input: the unsigned app the gate stored. These tests drive the real `readGateStored` reader with a stand-in gate
// (injected spawn, no process started) over a real store folder on disk, so the reply, the copy and the verification are the real code.
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { readGateStored } from "./gate-release-admission.mjs";
import { StoredAppError, acquireStoredApp, selectStoredApp } from "./stored-app-input.mjs";
import { UNSIGNED_APP_SCHEMA } from "./unsigned-app.mjs";

const COMMIT = "a".repeat(40);
const sha = (bytes) => createHash("sha256").update(bytes).digest("hex");
const EXPECT = { platform: "mac", app: "Demo", version: "1.2.3" };
const document = (over = {}) => ({ schema: UNSIGNED_APP_SCHEMA, app: "Demo", version: "1.2.3", platform: "mac", triples: ["universal-apple-darwin"], commit: COMMIT, payload: [{ role: "app", store: "Demo.app", restoreTo: "src-tauri/target/release/bundle/macos/Demo.app" }], tools: { rustc: "rustc 1.0\nhost: aarch64-apple-darwin" }, ...over });

// A store folder shaped like the gate's: <folder>/app/<payload>, and the reply map the gate would print for it (links as "link to <target>").
function scene(body, { doc = document(), extra = {} } = {}) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-stored-app-"));
  try {
    const folder = path.join(dir, "gate", "artifacts", "0123456789abcdef");
    const put = (rel, bytes) => { const file = path.join(folder, "app", ...rel.split("/")); fs.mkdirSync(path.dirname(file), { recursive: true }); fs.writeFileSync(file, bytes); };
    put("Demo.app/Contents/MacOS/demo", "binary-bytes");
    put("Demo.app/Contents/Info.plist", "<plist/>");
    fs.symlinkSync("Versions/A/Demo", path.join(folder, "app", "Demo.app", "Contents", "link"));
    put("unsigned-app.json", `${JSON.stringify(doc)}\n`);
    const files = () => {
      const map = {};
      const walk = (current, rel) => {
        for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
          const full = path.join(current, entry.name); const key = `${rel}/${entry.name}`;
          if (entry.isSymbolicLink()) map[key] = `link to ${fs.readlinkSync(full)}`;
          else if (entry.isDirectory()) walk(full, key);
          else map[key] = sha(fs.readFileSync(full));
        }
      };
      walk(path.join(folder, "app"), "app");
      return map;
    };
    const reply = (over = {}) => ({ commit: COMMIT, to: "build", class_a: "pass", build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", workspaces: { app: { not_stored: [], stored: [{ step: "build-app", class: "build", folder, sha256: files(), ...extra }] } }, ...over });
    let plan = reply();
    const spawn = (_gate, argv) => (argv[0] === "version" ? { status: 0, stdout: "simple-gate 99.0.0\n" } : { status: plan.class_a === "pass" ? 0 : 1, stdout: JSON.stringify(plan) });
    const readStored = (opts) => readGateStored({ ...opts, spawn, managedGate: () => ({ gate: "gate" }), readFile: () => Buffer.from("g") });
    const acquire = (over = {}) => acquireStoredApp({ commit: COMMIT, repo: dir, workDir: path.join(dir, "work"), expect: EXPECT, readStored, ...over });
    return body({ dir, folder, put, files, reply, say: (next) => { plan = next; }, readStored, acquire });
  } finally { fs.rmSync(dir, { recursive: true, force: true }); }
}
const refused = (fn, pattern) => assert.throws(fn, (error) => error instanceof StoredAppError && pattern.test(error.message), String(pattern));

test("positive control: the one stored step holding app/unsigned-app.json is copied, verified file by file and validated; the store is untouched", () => scene(({ dir, folder, acquire }) => {
  const before = fs.readFileSync(path.join(folder, "app", "Demo.app", "Contents", "MacOS", "demo"), "utf8");
  const got = acquire();
  assert.equal(got.selected.step, "build-app");
  assert.equal(got.document.app, "Demo");
  assert.equal(fs.readFileSync(path.join(dir, "work", "app", "Demo.app", "Contents", "MacOS", "demo"), "utf8"), before);
  const target = path.join("Versions", "A", "Demo");
  assert.equal(fs.readlinkSync(path.join(dir, "work", "app", "Demo.app", "Contents", "link")), target, "a link stays a link");
  assert.ok(Object.hasOwn(got.expected, "Demo.app/Contents/MacOS/demo") && Object.hasOwn(got.expected, "unsigned-app.json"), "expected is the reply's map without the app/ prefix");
  assert.equal(got.stored.entries.find((e) => e.rel === "app/Demo.app/Contents/link").digest, createHash("sha256").update(`link to ${target}`).digest("hex"), "a link's digest is the SHA-256 of the gate's text for it");
}));

test("the gate's kind field is accepted but never required; a step of another kind is refused", () => {
  scene(({ acquire }) => assert.equal(acquire().selected.kind, "app"), { extra: { kind: "app" } });
  scene(({ acquire }) => refused(() => acquire(), /kind "compiled"/), { extra: { kind: "compiled" } });
  scene(({ acquire }) => assert.equal(acquire().selected.kind, null));
});

test("package refuses when the store has no step that holds app/unsigned-app.json", () => scene(({ say, reply, acquire, folder, files }) => {
  const map = files(); delete map["app/unsigned-app.json"];
  say(reply({ workspaces: { app: { not_stored: [], stored: [{ step: "build-app", class: "build", folder, sha256: map, kind: "app" }] } } }));
  refused(() => acquire(), /no stored build step .* keeps app\/unsigned-app\.json/);
  say(reply({ workspaces: { app: { not_stored: [], stored: [] } } }));
  assert.throws(() => acquire(), StoredAppError);
}));

test("package refuses when the store holds two unsigned apps for the commit", () => scene(({ say, reply, acquire, folder, files }) => {
  const entry = { step: "build-app", class: "build", folder, sha256: files() };
  say(reply({ workspaces: { one: { not_stored: [], stored: [entry] }, two: { not_stored: [], stored: [{ ...entry, step: "build-app-2" }] } } }));
  refused(() => acquire(), /2 stored build steps keep app\/unsigned-app\.json/);
}));

test("package refuses when class A is not pass", () => scene(({ say, reply, acquire }) => {
  say(reply({ class_a: "fail" }));
  refused(() => acquire(), /Class A for .* is "fail"/);
  say(reply({ class_a: "none" }));
  refused(() => acquire(), /not "pass"/);
}));

test("package refuses when the required tests have not all passed", () => scene(({ say, reply, acquire }) => {
  say(reply({ tests_status: "fail" }));
  refused(() => acquire(), /tests_status .* "fail", not "pass"/);
  say(reply({ tests_status: undefined }));
  refused(() => acquire(), /tests_status/);
}));

test("package refuses when a stored file's bytes differ from the SHA-256 in the reply", () => scene(({ folder, acquire }) => {
  // The reply was made when the scene was built: the gate's map says the old digest; the file then changes in the store.
  fs.writeFileSync(path.join(folder, "app", "Demo.app", "Contents", "MacOS", "demo"), "tampered-bytes");
  refused(() => acquire(), /changed: app\/Demo\.app\/Contents\/MacOS\/demo/);
  assert.equal(fs.readFileSync(path.join(folder, "app", "Demo.app", "Contents", "MacOS", "demo"), "utf8"), "tampered-bytes", "the store itself is left exactly as it was found");
}));

test("package refuses when a file the reply lists is missing from the store", () => scene(({ folder, acquire, files, say, reply }) => {
  const map = files();
  fs.rmSync(path.join(folder, "app", "Demo.app", "Contents", "Info.plist"));
  say(reply({ workspaces: { app: { not_stored: [], stored: [{ step: "build-app", class: "build", folder, sha256: map }] } } }));
  refused(() => acquire(), /missing: app\/Demo\.app\/Contents\/Info\.plist/);
}));

test("package refuses when the store holds a file the reply does not list", () => scene(({ folder, acquire, files, say, reply }) => {
  const map = files();
  fs.writeFileSync(path.join(folder, "app", "Demo.app", "Contents", "planted.dylib"), "extra");
  say(reply({ workspaces: { app: { not_stored: [], stored: [{ step: "build-app", class: "build", folder, sha256: map }] } } }));
  refused(() => acquire(), /extra: app\/Demo\.app\/Contents\/planted\.dylib/);
}));

test("package refuses when a stored link points somewhere else than the reply says", () => scene(({ folder, acquire, files, say, reply }) => {
  const map = files();
  const link = path.join(folder, "app", "Demo.app", "Contents", "link");
  fs.rmSync(link); fs.symlinkSync("../../../elsewhere", link);
  say(reply({ workspaces: { app: { not_stored: [], stored: [{ step: "build-app", class: "build", folder, sha256: map }] } } }));
  refused(() => acquire(), /changed: app\/Demo\.app\/Contents\/link/);
}));

test("package refuses an unsigned-app.json that names another platform, app or version, or another schema", () => {
  for (const [over, pattern] of [
    [{ commit: "b" }, /commit is not a full 40-hex commit id/],
    [{ platform: "win" }, /platform is "win", not "mac"/],
    [{ app: "Other" }, /app is "Other", not "Demo"/],
    [{ version: "9.9.9" }, /version is "9\.9\.9", not "1\.2\.3"/],
    [{ schema: "rightkit.unsigned-app/2" }, /schema/],
    [{ payload: [{ role: "app", store: "../x", restoreTo: "a" }] }, /relative paths inside the app/],
  ]) scene(({ acquire }) => refused(() => acquire(), pattern), { doc: document(over) });
});

test("#2472: an app the gate reused from an earlier commit is packaged when the gate's reply for this commit lists it (CodeRight, a commit of test files only)", () => {
  const built = "b".repeat(40);
  scene(({ acquire, readStored, dir, say, reply, folder }) => {
    const got = acquire();
    assert.equal(got.document.commit, built);
    assert.equal(got.stored.reply.commit, COMMIT);
    assert.equal(selectStoredApp(readStored({ commit: COMMIT, to: "build", repo: dir }), { commit: COMMIT, platform: "mac" }).metadata.commit, built, "ship skips the build for it too");
    say(reply({ commit: built }));
    refused(() => acquire(), /answered for commit "b+", not a+/);
    say(reply());
    fs.writeFileSync(path.join(folder, "app", "unsigned-app.json"), `${JSON.stringify(document({ commit: "c".repeat(40) }))}\n`);
    refused(() => acquire({ readStored: () => got.stored }), /changed: app\/unsigned-app\.json/);
  }, { doc: document({ commit: built }) });
});

test("selectStoredApp refuses a reply it could not read at all, and files outside app/", () => {
  refused(() => selectStoredApp({ early: true, problems: ["no gate"] }, { commit: COMMIT }), /could not say what it stored/);
  refused(() => selectStoredApp({ ok: true, steps: [{ workspace: "w", step: "s", kind: null, folder: "/x", files: { "app/unsigned-app.json": "a".repeat(64), "other/file": "b".repeat(64) } }] }, { commit: COMMIT }), /outside app\//);
});
