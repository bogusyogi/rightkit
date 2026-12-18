import assert from "node:assert/strict";
import path from "node:path";
import test from "node:test";
import { generateCargoNotices } from "./cargo-license-notices.mjs";

test("cargo about gets absolute --config, --manifest-path and template paths, whatever the runner's working directory", () => {
  const appRoot = path.resolve("/repo/apps/coderight-tauri");
  const calls = [];
  const config = { app: "CodeRight", legal: { cargoNotices: { output: "legal/THIRD_PARTY_RUST_LICENSES.html", template: "legal/rust-licenses.hbs", config: "about.toml", manifestPath: "src-tauri/Cargo.toml", version: "1.0.0" } } };
  generateCargoNotices({
    appRoot, config, check: true,
    run: (args) => { calls.push(args); return { status: 0, stdout: "<html><body><p>licenses</p></body></html>" }; },
    exists: (file) => !String(file).endsWith(`${path.sep}.git`) || path.dirname(file) === path.resolve("/repo"),
    readText: () => "", readBytes: () => Buffer.from("lock"),
  });
  assert.equal(calls.length, 1);
  const args = calls[0];
  assert.equal(args[args.indexOf("--config") + 1], path.join(appRoot, "about.toml"));
  assert.equal(args[args.indexOf("--manifest-path") + 1], path.join(appRoot, "src-tauri", "Cargo.toml"));
  assert.equal(args.at(-1), path.join(appRoot, "legal", "rust-licenses.hbs"));
  assert.ok(args.filter((a) => /\.(toml|hbs)$/.test(a)).every((a) => path.isAbsolute(a)), args.join(" "));
});

test("cargo about writes to --output-file, which is read back, so PowerShell's pipe guard never trips", async () => {
  const fs = await import("node:fs");
  const appRoot = path.resolve("/repo/apps/coderight-tauri");
  const config = { app: "CodeRight", legal: { cargoNotices: { output: "legal/THIRD_PARTY_RUST_LICENSES.html", template: "legal/rust-licenses.hbs", manifestPath: "src-tauri/Cargo.toml" } } };
  let seen;
  const result = generateCargoNotices({
    appRoot, config, check: true,
    run: (args) => { seen = args; fs.writeFileSync(args[args.indexOf("--output-file") + 1], "<html><body><p>from file</p></body></html>"); return { status: 0, stdout: "" }; },
    exists: (file) => String(file).includes("rk-cargo-about-") ? fs.existsSync(file) : !String(file).endsWith(`${path.sep}.git`) || path.dirname(file) === path.resolve("/repo"),
    readText: (file) => (String(file).endsWith("package.json") ? '{"version":"1.0.0"}' : ""), readBytes: () => Buffer.from("lock"),
  });
  const out = seen[seen.indexOf("--output-file") + 1];
  assert.ok(path.isAbsolute(out));
  assert.equal(fs.existsSync(path.dirname(out)), false, "the private output folder is removed");
  // stdout was empty: without reading the file back this would fail with "cargo about produced no output".
  assert.ok(result.bytes > 0);
});
