// `node scripts/wasm.mjs build` compiles crates/rightkit-vault-extension-wasm into src/pkg/ (the .wasm and its JS glue);
// `node scripts/wasm.mjs copy <dir>` puts them beside a compiled output. Needs the wasm32-unknown-unknown target and a
// wasm-bindgen CLI of the version Cargo.lock pins (WASM_BINDGEN names one that is not on PATH).
import { execFileSync } from "node:child_process";
import { cpSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(pkg, "..", "..");
const out = join(pkg, "src", "pkg");
const [command, dir] = process.argv.slice(2);
const run = (program, args) => execFileSync(program, args, { cwd: repo, stdio: "inherit" });

if (command === "build") {
  run("cargo", ["build", "--locked", "-p", "rightkit-vault-extension-wasm", "--release", "--target", "wasm32-unknown-unknown"]);
  const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], { cwd: repo, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }));
  rmSync(out, { recursive: true, force: true });
  run(process.env.WASM_BINDGEN ?? "wasm-bindgen", [
    "--target", "web", "--out-dir", out, "--out-name", "core",
    join(metadata.target_directory, "wasm32-unknown-unknown", "release", "rightkit_vault_extension_wasm.wasm"),
  ]);
} else if (command === "copy" && dir) {
  cpSync(out, join(pkg, dir, "pkg"), { recursive: true });
} else {
  throw new Error("usage: wasm.mjs build | copy <dir>");
}
