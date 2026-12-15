// The proof ZIP reader of the publish route (reviewed-candidate.mjs proofZip). publish-direct 49485116947 refused
// @rightkit/release 0.6.103 on 15 December 2026: "unsafe/duplicate proof ZIP path", because the native artifacts carry
// stand-in compilers named c++, clang++ and g++. A "+" is not a separator; every unsafe name is still refused.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { test } from "node:test";
import { proofZip } from "./reviewed-candidate.mjs";

// A stored (uncompressed) ZIP of the given [name, text] members.
function zip(members) {
  const locals = []; const centrals = []; let offset = 0;
  for (const [name, text] of members) {
    const nameBytes = Buffer.from(name, "utf8"); const data = Buffer.from(text ?? "", "utf8"); const crc = zlib.crc32(data);
    const local = Buffer.alloc(30); local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18); local.writeUInt32LE(data.length, 22); local.writeUInt16LE(nameBytes.length, 26);
    const central = Buffer.alloc(46); central.writeUInt32LE(0x02014b50, 0); central.writeUInt16LE(20, 4); central.writeUInt16LE(20, 6);
    central.writeUInt32LE(crc, 16); central.writeUInt32LE(data.length, 20); central.writeUInt32LE(data.length, 24);
    central.writeUInt16LE(nameBytes.length, 28); central.writeUInt32LE((0x8000 | 0o644) << 16 >>> 0, 38); central.writeUInt32LE(offset, 42);
    locals.push(local, nameBytes, data); centrals.push(central, nameBytes); offset += 30 + nameBytes.length + data.length;
  }
  const directory = Buffer.concat(centrals); const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(members.length, 8); end.writeUInt16LE(members.length, 10);
  end.writeUInt32LE(directory.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...locals, directory, end]);
}

const read = (t, members, wanted = []) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-proof-zip-")); t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return proofZip(zip(members), path.join(dir, "proof.zip"), wanted);
};

test("a native artifact with stand-in compilers named c++, clang++ and g++ is read, and its proofs are exact", (t) => {
  const out = read(t, [["summary.json", "{\"ok\":true}"], ["journeys/run-1/native-gate/bin/native/c++", "#!"], ["journeys/run-1/native-gate/bin/native/clang++.exe", "MZ"], ["journeys/run-1/native-gate/bin/native/g++", "#!"]], ["summary.json"]);
  assert.deepEqual(out.proofs["summary.json"].value, { ok: true });
  assert.ok(out.names.includes("journeys/run-1/native-gate/bin/native/c++"));
});

test("unsafe proof ZIP names are still refused: a climb, an absolute path, a hidden or trailing-dot part, a backslash, a duplicate", (t) => {
  for (const name of ["../x", "a/../x", "/abs", ".hidden", "a/b.", "a\\b", "a/ b", "+lead"]) {
    assert.throws(() => read(t, [[name, "x"]]), /unsafe\/duplicate proof ZIP path/, name);
  }
  assert.throws(() => read(t, [["a", "x"], ["a", "y"]]), /unsafe\/duplicate proof ZIP path/, "a duplicate");
});
