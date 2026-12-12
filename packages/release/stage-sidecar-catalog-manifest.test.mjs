import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { catalogMetadataArgs, validateSidecarManifest } from "./stage-sidecar.mjs";

// A native library whose catalog crate sits in a Cargo workspace that is not beside the release config (MailRight: src-tauri/Cargo.toml).
const entry = (catalog) => ({ sidecars: [{ kind: "native-library", library: "onnxruntime", version: "1.24.4", catalog, resourceDir: "src-tauri/resources/onnxruntime", platforms: ["win"] }] });
const spec = (manifest) => JSON.stringify(validateSidecarManifest(entry(manifest), { target: "x86_64-pc-windows-msvc" }));

test("a { crate } catalog may name the Cargo.toml whose graph holds the crate", () => {
  const out = spec({ crate: "rightkit-ffmpeg", manifest: "src-tauri/Cargo.toml" });
  assert.match(out, /"via":"crate","crate":"rightkit-ffmpeg","file":"catalog\/native-libraries.json","manifest":"src-tauri\/Cargo.toml"/);
  assert.doesNotMatch(spec({ crate: "rightkit-ffmpeg" }), /"manifest"/);
});

test("the manifest stays inside the app and names a Cargo.toml", () => {
  assert.throws(() => spec({ crate: "rightkit-ffmpeg", manifest: "../rightkit/Cargo.toml" }));
  assert.throws(() => spec({ crate: "rightkit-ffmpeg", manifest: "src-tauri/tauri.conf.json" }), /must name a Cargo.toml/);
  assert.throws(() => spec({ crate: "rightkit-ffmpeg", workspace: "src-tauri" }), /unknown key/);
});

test("the catalog lookup queries the named Cargo.toml with --manifest-path, and the app root without one", () => {
  const appRoot = path.resolve("/apps/mailright");
  const parsed = (catalog) => validateSidecarManifest(entry(catalog), { target: "x86_64-pc-windows-msvc" }).entries[0].catalogSpec;
  assert.deepEqual(catalogMetadataArgs(parsed({ crate: "rightkit-ffmpeg", manifest: "src-tauri/Cargo.toml" }), appRoot),
    ["metadata", "--frozen", "--format-version", "1", "--manifest-path", path.resolve(appRoot, "src-tauri/Cargo.toml")]);
  assert.deepEqual(catalogMetadataArgs(parsed({ crate: "rightkit-ffmpeg" }), appRoot), ["metadata", "--frozen", "--format-version", "1"]);
});
