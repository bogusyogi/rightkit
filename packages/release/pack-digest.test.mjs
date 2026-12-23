import assert from "node:assert/strict";
import test from "node:test";
import zlib from "node:zlib";
import { createHash } from "node:crypto";
import { CONTENT_DIGEST_DOMAIN, exclusionsFor, npmContentDigest } from "./pack-digest.mjs";
import { canonicalJson } from "./receipt-signature.mjs";

const sha256 = (data) => createHash("sha256").update(data).digest("hex");

function header(name, size, mode, flag) {
  const block = Buffer.alloc(512);
  block.write(name, 0, "utf8");
  block.write(`${mode.toString(8).padStart(7, "0")}\0`, 100, "ascii");
  block.write(`${size.toString(8).padStart(11, "0")}\0`, 124, "ascii");
  block.write(flag, 156, "ascii");
  block.write("        ", 148, "ascii");
  let sum = 0;
  for (const byte of block) sum += byte;
  block.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148, "ascii");
  return block;
}

function tgz(files) {
  const parts = [];
  for (const [name, body, mode = 0o644] of files) {
    const data = Buffer.from(body);
    parts.push(header(name, data.length, mode, "0"), data, Buffer.alloc((512 - (data.length % 512)) % 512));
  }
  parts.push(Buffer.alloc(1024));
  return zlib.gzipSync(Buffer.concat(parts));
}

test("canonicalJson writes rows as the exact-archive digest has always encoded them", () => {
  assert.equal(canonicalJson([["a\"b\\c\n", "file", true, "00"], ["p", "directory", false, "ff"]]), '[["a\\"b\\\\c\\u000a","file",true,"00"],["p","directory",false,"ff"]]');
});

test("the content digest is the SHA-256 of the domain line and the sorted rows, byte for byte", () => {
  const archive = tgz([["package/b.txt", "bee"], ["package/a.sh", "#!/bin/sh\n", 0o755]]);
  const rows = [
    ["package/a.sh", "file", true, sha256("#!/bin/sh\n")],
    ["package/b.txt", "file", false, sha256("bee")],
  ];
  const want = sha256(`${CONTENT_DIGEST_DOMAIN}\n${canonicalJson(rows)}`);
  const got = npmContentDigest(archive);
  assert.equal(got.contentSha256, want);
  assert.equal(got.entries, 2);
  assert.deepEqual(got.excluded, {});
  // Pinned vector: a change to the encoding changes every published content digest.
  assert.equal(got.contentSha256, "117e94affac525a9467501f2b394e668817e98c697cda06eec2dfe9349d1ee3c");
});

test("an excluded path is reported and left out of the digest; a changed byte changes the digest", () => {
  const a = tgz([["package/a.txt", "one"], ["package/bin/x", "sealed"]]);
  const b = tgz([["package/a.txt", "one"], ["package/bin/x", "other"]]);
  const da = npmContentDigest(a, { exclude: ["package/bin/x"] });
  const db = npmContentDigest(b, { exclude: ["package/bin/x"] });
  assert.equal(da.contentSha256, db.contentSha256);
  assert.deepEqual(Object.keys(da.excluded), ["package/bin/x"]);
  assert.notEqual(npmContentDigest(a).contentSha256, npmContentDigest(b).contentSha256);
});

test("a corrupt archive is refused and exclusions apply to the swap-helper package only", () => {
  assert.throws(() => npmContentDigest(Buffer.from("not gzip")), /not a readable gzip/);
  assert.throws(() => npmContentDigest(zlib.gzipSync(Buffer.alloc(512, 1))), /bad checksum|malformed/);
  assert.deepEqual(exclusionsFor("some-other-package"), []);
  assert.equal(exclusionsFor("@rightkit/release").length, 2);
});
