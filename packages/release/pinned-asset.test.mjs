import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createHash } from "node:crypto";
import { fetchPinnedAsset } from "./pinned-asset.mjs";

const sha = (b) => createHash("sha256").update(b).digest("hex");
/** A one-member stored zip, with only the fields the reader uses. */
function zip(name, data) {
  const local = Buffer.alloc(30);
  local.writeUInt16LE(name.length, 26);
  const central = Buffer.alloc(46);
  central.writeUInt32LE(0x02014b50, 0);
  central.writeUInt32LE(data.length, 20);
  central.writeUInt16LE(name.length, 28);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(1, 10);
  end.writeUInt32LE(30 + name.length + data.length, 16);
  return Buffer.concat([local, Buffer.from(name), data, central, Buffer.from(name), end]);
}

test("a pinned member is written to every target; a changed one is refused and nothing is written", async () => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-pinned-asset-"));
  const data = Buffer.from("font");
  const archive = zip("a/f.woff2", data);
  const targets = [path.join(root, "one", "f"), path.join(root, "two", "f")];
  const warnings = [];
  const options = { url: "https://example.invalid/x", archiveSha256: sha(archive), member: "a/f.woff2", memberSha256: sha(data), targets, log: () => {}, warn: (line) => warnings.push(line), fetcher: async () => new Response(archive) };
  try {
    await assert.rejects(fetchPinnedAsset({ ...options, memberSha256: sha(Buffer.from("other")) }), /SHA-256 mismatch/);
    assert.ok(targets.every((file) => !fs.existsSync(file)));
    assert.equal(await fetchPinnedAsset({ ...options, archiveSha256: "0".repeat(64) }), true);
    assert.equal(warnings.length, 1);
    assert.deepEqual(targets.map((file) => fs.readFileSync(file, "utf8")), ["font", "font"]);
    assert.equal(await fetchPinnedAsset({ ...options, fetcher: () => assert.fail("fetched again") }), false);
  } finally { fs.rmSync(root, { recursive: true, force: true }); }
});
