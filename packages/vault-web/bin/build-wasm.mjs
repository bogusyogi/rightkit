#!/usr/bin/env node
// rightkit-vault-wasm-build: the reproducible build of an app's web vault core from the published crate rightkit-vault-wasm.
//   run in : the app's web package (it holds wasm/Cargo.toml with exact pins, and wasm/Cargo.lock)
//   output : pkg/rp_wasm.js, pkg/rp_wasm_bg.wasm, *.d.ts, and pkg/wasm-build.json (pins and SHA-256, for provenance)
//   --install-tools : add the rustup target and install the pinned `wasm-bindgen` CLI, then stop without building (CI).
// A build needs both on PATH. It checks both pins and installs nothing.
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, readFileSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const CRATE = "rightkit-vault-wasm";
const OUT_NAME = "rp_wasm";
const EXPORTS = ["abi_version", "kdf_capacity_kib", "generate_password", "VaultCore", "vault_open_with_prf"];

/** The exact version (`name = "=x.y.z"`) a manifest pins, or an error. */
export function pinnedVersion(manifest, name) {
  const line = manifest.split(/\r?\n/).find((l) => l.startsWith(`${name} = "=`));
  const version = line?.match(/^[\w-]+ = "=([^"]+)"$/)?.[1];
  if (!version) throw new Error(`${name} is not pinned with = in wasm/Cargo.toml`);
  return version;
}

/** The version a Cargo.lock holds for a crate, or undefined. */
export function lockedVersion(lock, name) {
  const lines = lock.split(/\r?\n/);
  const at = lines.indexOf(`name = "${name}"`);
  return at < 0 ? undefined : lines[at + 1]?.match(/^version = "([^"]+)"$/)?.[1];
}

/** Both pins, each equal to the lockfile's version. */
export function readPins(manifest, lock) {
  const pin = (name) => {
    const pinned = pinnedVersion(manifest, name);
    const locked = lockedVersion(lock, name);
    if (locked !== pinned) throw new Error(`Cargo.lock has ${name} ${locked ?? "nowhere"}, Cargo.toml pins ${pinned}`);
    return pinned;
  };
  return { crate: pin(CRATE), wasmBindgen: pin("wasm-bindgen") };
}

/** The names the client needs that the generated module does not export. */
export function missingExports(js) {
  return EXPORTS.filter((name) => !new RegExp(`export .*\\b${name}\\b`).test(js));
}

/** The commands that put a build's tools on the machine: the wasm target and the CLI of the pinned wasm-bindgen. */
export function toolInstallCommands(wasmBindgen) {
  return [
    ["rustup", ["target", "add", "wasm32-unknown-unknown"]],
    ["cargo", ["install", "wasm-bindgen-cli", "--version", wasmBindgen, "--locked"]],
  ];
}

function run(command, args, options = {}) {
  const done = spawnSync(command, args, { stdio: "inherit", encoding: "utf8", ...options });
  if (done.error) throw new Error(`${command} did not start: ${done.error.message}`);
  if (done.status !== 0) throw new Error(`${command} failed (exit ${done.status ?? done.signal})`);
  return done.stdout;
}

async function main(argv) {
  const web = resolve(".");
  const manifest = join(web, "wasm", "Cargo.toml");
  const lock = join(web, "wasm", "Cargo.lock");
  const out = join(web, "pkg");
  if (!existsSync(lock)) throw new Error("wasm/Cargo.lock is missing: generate it once with an allowed lockfile run and commit it");
  const pins = readPins(readFileSync(manifest, "utf8"), readFileSync(lock, "utf8"));
  if (argv.includes("--install-tools")) {
    for (const [command, args] of toolInstallCommands(pins.wasmBindgen)) run(command, args);
    return;
  }
  const { WASM_HEAP_CEILING_BYTES } = await import("../dist/wasm.js");
  const cli = run("wasm-bindgen", ["--version"], { stdio: ["ignore", "pipe", "inherit"] }).trim().split(/\s+/)[1];
  if (cli !== pins.wasmBindgen) throw new Error(`wasm-bindgen CLI is ${cli}, expected ${pins.wasmBindgen}`);

  // Paths are remapped so the .wasm does not embed the build machine's home or checkout location.
  const env = { ...process.env };
  delete env.CARGO_ENCODED_RUSTFLAGS;
  const cargoHome = env.CARGO_HOME || join(homedir(), ".cargo");
  env.RUSTFLAGS = `-C link-arg=--max-memory=${WASM_HEAP_CEILING_BYTES} --remap-path-prefix=${cargoHome}=/cargo --remap-path-prefix=${web}=/web`;
  const target = join(web, "wasm", "target");
  run("cargo", ["build", "--locked", "--manifest-path", manifest, "--target-dir", target, "-p", CRATE, "--lib", "--release", "--target", "wasm32-unknown-unknown"], { env });

  rmSync(out, { recursive: true, force: true });
  run("wasm-bindgen", ["--target", "web", "--out-dir", out, "--out-name", OUT_NAME, join(target, "wasm32-unknown-unknown", "release", `${CRATE.replaceAll("-", "_")}.wasm`)]);
  const js = join(out, `${OUT_NAME}.js`);
  const wasm = join(out, `${OUT_NAME}_bg.wasm`);
  for (const file of [js, wasm]) if (!existsSync(file) || statSync(file).size === 0) throw new Error(`wasm-bindgen did not write ${file}`);
  const missing = missingExports(readFileSync(js, "utf8"));
  if (missing.length) throw new Error(`${OUT_NAME}.js does not export ${missing.join(", ")}`);

  const sha = createHash("sha256").update(readFileSync(wasm)).digest("hex");
  const record = { crate: CRATE, version: pins.crate, wasmBindgen: pins.wasmBindgen, maxMemoryBytes: WASM_HEAP_CEILING_BYTES, [`${OUT_NAME}_bg.wasm`]: sha };
  writeFileSync(join(out, "wasm-build.json"), `${JSON.stringify(record, null, 2)}\n`);
  console.log(`built pkg: ${CRATE} ${pins.crate}, wasm-bindgen ${pins.wasmBindgen}, sha256 ${sha}`);
}

if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  main(process.argv.slice(2)).catch((error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
}
