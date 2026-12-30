// `node scripts/wasm.mjs build` compiles crates/rightkit-vault-extension-wasm into src/pkg/ (the .wasm and its JS glue).
// Its declarations, src/pkg/core.d.ts, are committed, so a type check needs no compile: a build that generates others
// fails, and `node scripts/wasm.mjs types` builds and writes the new ones.
// `node scripts/wasm.mjs copy <dir>` puts them beside a compiled output. Needs the wasm32-unknown-unknown target and a
// wasm-bindgen CLI of the version Cargo.lock pins (WASM_BINDGEN names one that is not on PATH).
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const repo = join(pkg, "..", "..");
const out = join(pkg, "src", "pkg");
const [command, dir] = process.argv.slice(2);
const run = (program, args) => execFileSync(program, args, { cwd: repo, stdio: "inherit" });

const declarations = join(out, "core.d.ts");
// The raw exports of the module carry names that change with the compiler's hashes; nothing here reads them.
const stable = (text) => text.replaceAll("\r\n", "\n").replace(/(export interface InitOutput \{\n)[\s\S]*?\n\}/, "$1    readonly memory: WebAssembly.Memory;\n}");

if (command === "build" || command === "types") {
  const committed = existsSync(declarations) ? stable(readFileSync(declarations, "utf8")) : "";
  run("cargo", ["build", "--locked", "-p", "rightkit-vault-extension-wasm", "--release", "--target", "wasm32-unknown-unknown"]);
  const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--format-version", "1", "--no-deps"], { cwd: repo, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }));
  rmSync(out, { recursive: true, force: true });
  run(process.env.WASM_BINDGEN ?? "wasm-bindgen", [
    "--target", "web", "--out-dir", out, "--out-name", "core",
    join(metadata.target_directory, "wasm32-unknown-unknown", "release", "rightkit_vault_extension_wasm.wasm"),
  ]);
  const generated = stable(readFileSync(declarations, "utf8"));
  writeFileSync(declarations, command === "types" ? generated : committed);
  if (command === "build" && generated !== committed) {
    throw new Error("src/pkg/core.d.ts is not what crates/rightkit-vault-extension-wasm exports: run `node scripts/wasm.mjs types` and commit it");
  }
} else if (command === "copy" && dir) {
  cpSync(out, join(pkg, dir, "pkg"), { recursive: true });
} else {
  throw new Error("usage: wasm.mjs build | types | copy <dir>");
}
