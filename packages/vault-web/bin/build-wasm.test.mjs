import assert from "node:assert/strict";
import { test } from "node:test";
import { missingExports, readPins, toolInstallCommands } from "./build-wasm.mjs";

const manifest = (crate, bindgen) => `[dependencies]\nrightkit-vault-wasm = "${crate}"\nwasm-bindgen = "${bindgen}"\n`;
const lock = (crate, bindgen) =>
  `[[package]]\nname = "rightkit-vault-wasm"\nversion = "${crate}"\n\n[[package]]\nname = "wasm-bindgen"\nversion = "${bindgen}"\n\n[[package]]\nname = "wasm-bindgen-macro"\nversion = "9.9.9"\n`;

test("both exact pins must equal the lockfile", () => {
  assert.deepEqual(readPins(manifest("=0.2.0", "=0.2.130"), lock("0.2.0", "0.2.130")), { crate: "0.2.0", wasmBindgen: "0.2.130" });
  assert.throws(() => readPins(manifest("=0.2.0", "=0.2.130"), lock("0.1.0", "0.2.130")), /has rightkit-vault-wasm 0\.1\.0, Cargo\.toml pins 0\.2\.0/);
  assert.throws(() => readPins(manifest("=0.2.0", "=0.2.130"), lock("0.2.0", "0.2.129")), /has wasm-bindgen 0\.2\.129/);
  assert.throws(() => readPins(manifest("=0.2.0", "=0.2.130"), ""), /nowhere/);
});

test("a range is not a pin", () => {
  assert.throws(() => readPins(manifest("0.2.0", "=0.2.130"), lock("0.2.0", "0.2.130")), /rightkit-vault-wasm is not pinned/);
  assert.throws(() => readPins(manifest("=0.2.0", "^0.2.130"), lock("0.2.0", "0.2.130")), /wasm-bindgen is not pinned/);
});

test("a module without a needed export is named", () => {
  const all = "export function abi_version() {}\nexport function kdf_capacity_kib() {}\nexport function generate_password() {}\nexport class VaultCore {}\nexport function vault_open_with_prf() {}\n";
  assert.deepEqual(missingExports(all), []);
  assert.deepEqual(missingExports(all.replace("export class VaultCore", "export class VaultCoreX")), ["VaultCore"]);
  assert.deepEqual(missingExports(all.replace("export function vault_open_with_prf", "export function vault_open_with_prf_x")), ["vault_open_with_prf"]);
});

test("the tools installed are the wasm target and the CLI of the pinned version", () => {
  assert.deepEqual(toolInstallCommands("0.2.130"), [
    ["rustup", ["target", "add", "wasm32-unknown-unknown"]],
    ["cargo", ["install", "wasm-bindgen-cli", "--version", "0.2.130", "--locked"]],
  ]);
});
