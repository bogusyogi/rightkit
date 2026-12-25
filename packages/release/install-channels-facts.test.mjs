import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { main } from "./install-channels.mjs";

const sha256 = (text) => createHash("sha256").update(text).digest("hex");

function app(t, installChannels = { description: "Editor, a text editor", homepage: "https://example.test/", windowsExe: "editor.exe" }) {
  const root = mkdtempSync(path.join(tmpdir(), "rk-facts-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(path.join(root, "src-tauri"));
  writeFileSync(path.join(root, "src-tauri", "tauri.conf.json"), JSON.stringify({
    productName: "Editor",
    version: "1.2.3",
    identifier: "test.example.editor",
    bundle: { publisher: "Example LLC", macOS: { providerShortName: "ABCDE12345" } },
  }));
  const artifacts = (versionedKey) => ({ installer: { artifacts: [{ versionedKey }] } });
  const config = {
    app: "editor",
    installChannels,
    targets: { mac: artifacts("editor/versions/1.2.3/Editor.dmg"), win: artifacts("editor/versions/1.2.3/Editor-setup.exe") },
  };
  writeFileSync(path.join(root, "right-release.config.mjs"), `export default ${JSON.stringify(config)};\n`);
  writeFileSync(path.join(root, "Editor.dmg"), "dmg");
  writeFileSync(path.join(root, "setup.exe"), "exe");
  return root;
}

const run = (root, extra = []) => main(["facts", "--config", path.join(root, "right-release.config.mjs"), "--host", "https://example.test",
  "--download-host", "https://files.example.test/", "--mac-dmg", path.join(root, "Editor.dmg"), "--out", path.join(root, "facts.json"), ...extra]);

test("facts come from the two configs and the installers on disk", async (t) => {
  const root = app(t);
  assert.equal(await run(root, ["--windows-installer", path.join(root, "setup.exe")]), 0);
  assert.deepEqual(JSON.parse(readFileSync(path.join(root, "facts.json"), "utf8")), {
    app: "editor",
    productName: "Editor",
    version: "1.2.3",
    publisher: "Example LLC",
    description: "Editor, a text editor",
    homepage: "https://example.test/",
    host: "https://example.test",
    mac: { url: "https://files.example.test/editor/versions/1.2.3/Editor.dmg", sha256: sha256("dmg"), size: 3, teamId: "ABCDE12345", bundleId: "test.example.editor", appName: "Editor.app", destination: "/Applications" },
    windows: { url: "https://files.example.test/editor/versions/1.2.3/Editor-setup.exe", sha256: sha256("exe"), size: 3, signerSubject: "CN=Example LLC", installDirectory: "%LOCALAPPDATA%\\Editor", exe: "editor.exe" },
  });
});

test("facts the channel renderers refuse are not written", async (t) => {
  const root = app(t, { description: "", homepage: "https://example.test/", windowsExe: "editor.exe" });
  assert.equal(await run(root), 1);
  assert.throws(() => readFileSync(path.join(root, "facts.json")), /ENOENT/);
});

test("an unknown flag or a missing argument is a usage error", async (t) => {
  const root = app(t);
  assert.equal(await run(root, ["--unknown", "x"]), 2);
  assert.equal(await main(["facts", "--host", "https://example.test"]), 2);
});
