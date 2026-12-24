import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { APP_MANIFEST_RULES } from "./app-manifest-rules.mjs";

const app = ({ conf = {}, files = {} } = {}) => ({
  "package.json": JSON.stringify({ scripts: { dev: "vite" } }),
  "src-tauri/tauri.conf.json": JSON.stringify({ version: "1.2.0", build: { devUrl: "http://127.0.0.1:5190", frontendDist: "../dist" }, ...conf }),
  "src-tauri/Cargo.toml": '[package]\nname = "a"\nversion = "1.2.0"\n\n[dependencies]\nserde = { version = "1" }\n',
  "src-tauri/capabilities/default.json": JSON.stringify({ permissions: ["core:default", "updater:default", { identifier: "process:allow-restart" }] }),
  "right-release.config.json": JSON.stringify({ version: { $fromJson: { file: "src-tauri/tauri.conf.json", pointer: "/version" } } }),
  "vite.config.ts": 'export default defineConfig({ server: { host: "127.0.0.1", port: 5190 }, build: { outDir: "dist" } });\n',
  "src/updates.ts": 'import { check } from "@tauri-apps/plugin-updater";\nimport { relaunch } from "@tauri-apps/plugin-process";\n',
  ...files,
});
function run(t, id, files) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-manifest-rules-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  for (const [file, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(root, file)), { recursive: true });
    fs.writeFileSync(path.join(root, file), text);
  }
  return APP_MANIFEST_RULES.find((r) => r.id === id).run({ root, files: Object.keys(files) }).map((f) => f.subject);
}

test("an app whose manifests agree has no finding", (t) => {
  for (const rule of APP_MANIFEST_RULES) assert.deepEqual(run(t, rule.id, app()), [], rule.id);
});

test("app-version names the manifest that says another version", (t) => {
  assert.deepEqual(run(t, "app-version", app({ files: { "src-tauri/Cargo.toml": '[package]\nversion = "1.1.0"\n' } })), ["src-tauri/Cargo.toml"]);
  assert.deepEqual(run(t, "app-version", app({ files: { "right-release.config.json": JSON.stringify({ version: "1.1.0" }) } })), ["right-release.config.json"]);
  const named = { "package.json": JSON.stringify({ version: "0.0.0" }), "right-release.config.json": JSON.stringify({ version: { $fromJson: { file: "package.json", pointer: "/version" } } }) };
  assert.deepEqual(run(t, "app-version", app({ files: named })), ["package.json"]);
  assert.deepEqual(run(t, "app-version", app({ files: { "src-tauri/Cargo.toml": '[package]\nversion.workspace = true\n\n[dependencies.x]\nversion = "9.0.0"\n' } })), []);
});

test("plugin-grant finds a plugin call that no capability allows", (t) => {
  const ungranted = { "src-tauri/capabilities/default.json": JSON.stringify({ permissions: ["core:default"] }) };
  assert.deepEqual(run(t, "plugin-grant", app({ files: ungranted })), ["src-tauri:updater", "src-tauri:process"]);
  assert.deepEqual(run(t, "plugin-grant", app({ files: { ...ungranted, "src/updates.ts": 'const u = await import("@tauri-apps/plugin-updater");\n' } })), ["src-tauri:updater"]);
  const unused = 'import type { Update } from "@tauri-apps/plugin-updater";\nimport { type DownloadEvent } from "@tauri-apps/plugin-updater";\n// import { exit } from "@tauri-apps/plugin-process";\nconst doc = \'import { exit } from "@tauri-apps/plugin-process"\';\n';
  assert.deepEqual(run(t, "plugin-grant", app({ files: { ...ungranted, "src/updates.ts": unused } })), []);
});

test("dev-wiring finds a port or output folder that Tauri does not look at", (t) => {
  const moved = { build: { devUrl: "http://localhost:5191", frontendDist: "../build" } };
  assert.deepEqual(run(t, "dev-wiring", app({ conf: moved })), ["src-tauri:devUrl:5191", "src-tauri:frontendDist:../build"]);
  const computed = { "vite.config.ts": "export default { server: { port: Number(process.env.PORT) || 5190 }, build: { outDir: out } };\n" };
  assert.deepEqual(run(t, "dev-wiring", app({ conf: moved, files: computed })), []);
  const defaults = { build: { devUrl: "http://localhost:5173", frontendDist: "../dist" } };
  const elsewhere = { "vite.config.ts": 'export default { server: { hmr: { port: 5190 } }, build: { outDir: mobile ? "m" : undefined } };\n' };
  assert.deepEqual(run(t, "dev-wiring", app({ conf: defaults, files: elsewhere })), []);
  const otherConfig = { "package.json": JSON.stringify({ scripts: { dev: "vite --config other.ts", build: "vite build --config other.ts" } }) };
  assert.deepEqual(run(t, "dev-wiring", app({ conf: moved, files: otherConfig })), []);
  const overridden = { "package.json": JSON.stringify({ scripts: { dev: "vite --port 5191", build: "vite build --outDir build" } }) };
  assert.deepEqual(run(t, "dev-wiring", app({ conf: moved, files: overridden })), []);
});

test("placeholder-stand-in finds an entry whose local file is gone", (t) => {
  const ledger = (standIn) => ({ "placeholders.json": JSON.stringify({ npm: { "@x/y": { standIn } } }), "src/shim/index.ts": "" });
  assert.deepEqual(run(t, "placeholder-stand-in", ledger("src/shim")), []);
  assert.deepEqual(run(t, "placeholder-stand-in", ledger("none (media apps add it)")), []);
  assert.deepEqual(run(t, "placeholder-stand-in", ledger("src/gone.ts")), ["placeholders.json:@x/y"]);
});
