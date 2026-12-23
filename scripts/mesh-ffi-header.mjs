#!/usr/bin/env node

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (path) => readFileSync(join(root, path), "utf8");

const sourcePath = "crates/rightkit-mesh-ffi/src/lib.rs";
const headerPath = "crates/rightkit-mesh-ffi/include/rightkit_mesh_ffi.h";
const swiftHeaderPath = "swift/RightKitSwift/Sources/CRightKitMeshFFI/include/rightkit_mesh_ffi.h";

const cTypes = new Map([
  ["*const c_char", "const char*"],
  ["*mut c_char", "char*"],
  ["*const u8", "const uint8_t*"],
  ["*mut u8", "uint8_t*"],
  ["*mut *mut u8", "uint8_t**"],
  ["*mut usize", "size_t*"],
  ["usize", "size_t"],
  ["u8", "uint8_t"],
  ["u16", "uint16_t"],
  ["u32", "uint32_t"],
  ["u64", "uint64_t"],
  ["i32", "int32_t"],
  ["i64", "int64_t"],
  ["bool", "bool"],
]);

const squash = (text) => text.replace(/\s+/g, " ").trim();
const tight = (text) => squash(text).replace(/\s*\*\s*/g, "*");

function fromRust(source) {
  const found = new Map();
  const pattern = /pub (?:unsafe )?extern "C" fn (\w+)\(([^)]*)\)\s*(?:->\s*([^{]+?))?\s*\{/g;
  for (const match of source.matchAll(pattern)) {
    const [, name, rawParams, rawReturn] = match;
    const convert = (rust) => {
      const key = squash(rust).replace(/\s*\*\s*/g, "*").replace(/\*(const|mut)/g, "*$1 ");
      const c = cTypes.get(squash(key));
      if (!c) throw new Error(`${sourcePath}: ${name} uses ${rust.trim()}, which has no C mapping here`);
      return c;
    };
    const params = squash(rawParams)
      .split(",")
      .map((part) => part.trim())
      .filter(Boolean)
      .map((part) => convert(part.slice(part.indexOf(":") + 1)));
    found.set(name, { ret: rawReturn ? convert(rawReturn) : "void", params });
  }
  return found;
}

function fromHeader(source) {
  const found = new Map();
  const stripped = source
    .replace(/\/\*[\s\S]*?\*\//g, "")
    .replace(/\/\/.*$/gm, "")
    .replace(/^\s*#.*$/gm, "")
    .replace(/extern "C" \{/g, "")
    .replace(/^\s*\}\s*$/gm, "");
  const pattern = /([A-Za-z_][\w\s*]*?)\s*\b(rkmesh_\w+)\s*\(([^)]*)\)\s*;/g;
  for (const match of stripped.matchAll(pattern)) {
    const [, rawReturn, name, rawParams] = match;
    const list = squash(rawParams);
    const params =
      list === "" || list === "void"
        ? []
        : list.split(",").map((part) => tight(part.replace(/^(.*?[\s*])\w+$/, "$1")));
    found.set(name, { ret: tight(rawReturn), params });
  }
  return found;
}

const rust = fromRust(read(sourcePath));
const header = fromHeader(read(headerPath));
const problems = [];

for (const [name, want] of rust) {
  const have = header.get(name);
  if (!have) {
    problems.push(`${headerPath}: ${name} is exported by ${sourcePath} but not declared`);
    continue;
  }
  const wantText = `${want.ret} ${name}(${want.params.join(", ")})`;
  const haveText = `${have.ret} ${name}(${have.params.join(", ")})`;
  if (wantText !== haveText) {
    problems.push(`${headerPath}: ${haveText} differs from ${sourcePath}: ${wantText}`);
  }
}
for (const name of header.keys()) {
  if (!rust.has(name)) problems.push(`${headerPath}: ${name} is declared but ${sourcePath} does not export it`);
}
if (rust.size === 0) problems.push(`${sourcePath}: no extern "C" functions found`);
if (read(swiftHeaderPath) !== read(headerPath)) problems.push(`${swiftHeaderPath}: differs from ${headerPath}`);

if (problems.length > 0) {
  for (const problem of problems) console.error(problem);
  process.exit(1);
}
console.log(`ffi header: ${rust.size} exported functions match ${headerPath}`);
