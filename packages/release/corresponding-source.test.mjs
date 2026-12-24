import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { linkSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { buildArchive, buildDeterministicTar, main, REQUIRED_ROW_FIELDS, RowError, validateRow } from "./corresponding-source.mjs";

function fixture(t) {
  const repo = mkdtempSync(path.join(tmpdir(), "rk-corresponding-source-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  const src = path.join(repo, "runtime/source/demo");
  mkdirSync(path.join(src, "sub"), { recursive: true });
  writeFileSync(path.join(src, "README"), "demo source snapshot\n");
  writeFileSync(path.join(src, "sub", "main.c"), "int main(void){return 0;}\n");
  mkdirSync(path.join(repo, "notices/demo"), { recursive: true });
  writeFileSync(path.join(repo, "notices/demo/THIRD_PARTY.yml"), "schema_version: 1\n");
  const row = {
    component: "demo", version: "1.0", target: "self-test", source_root: "runtime/source/demo",
    source_revision: "0".repeat(40), configure_args: ["--disable-network"], patches: [],
    source_sha256: "0".repeat(64), binary_sha256: "ab".repeat(32), notice_path: "notices/demo/THIRD_PARTY.yml",
  };
  return { repo, src, row };
}

test("two builds are byte-identical and the manifest hashes the archive", (t) => {
  const { repo, row } = fixture(t);
  const [a, b] = ["out-a", "out-b"].map((out) => {
    const manifest = buildArchive(row, repo, path.join(repo, out));
    return { manifest, bytes: readFileSync(path.join(repo, out, manifest.archive)), text: readFileSync(path.join(repo, out, "demo-1.0-self-test.manifest.json"), "utf8") };
  });
  assert.deepEqual(a.bytes, b.bytes);
  assert.equal(a.text, b.text);
  assert.equal(a.manifest.source_sha256, createHash("sha256").update(a.bytes).digest("hex"));
  assert.equal(a.manifest.binary_sha256, "ab".repeat(32));
  assert.ok(a.text.startsWith('{\n  "archive": '));
});

test("the tar is sorted USTAR with fixed metadata, padded to whole records", (t) => {
  const { src } = fixture(t);
  const tar = buildDeterministicTar(src);
  assert.equal(tar.length % 10240, 0);
  const field = (block, offset, length) => tar.toString("utf8", block * 512 + offset, block * 512 + offset + length).replace(/\0+$/, "");
  // README header, README data, sub/ header, sub/main.c header.
  assert.deepEqual([0, 2, 3].map((block) => field(block, 0, 100)), ["README", "sub/", "sub/main.c"]);
  assert.equal(field(0, 100, 8), "0000644");
  assert.equal(field(2, 100, 8), "0000755");
  assert.equal(field(0, 136, 12), "00000000000");
  assert.equal(field(0, 257, 8), "ustar\u000000");
});

test("a row missing any contract field, or pointing outside what exists, is refused", (t) => {
  const { repo, row } = fixture(t);
  for (const field of REQUIRED_ROW_FIELDS) {
    const broken = { ...row };
    delete broken[field];
    assert.throws(() => validateRow(broken, repo), RowError, field);
  }
  for (const [change, message] of [
    [{ notice_path: "notices/absent/THIRD_PARTY.yml" }, /notice_path does not exist/],
    [{ source_root: ".." }, /escapes the repository/],
    [{ source_root: "runtime/source/absent" }, /source_root does not exist/],
    [{ patches: ["absent.patch"] }, /patch does not exist/],
    [{ patches: "none" }, /patches must be a list/],
    [{ configure_args: "--x" }, /configure_args must be a list/],
    [{ binary_sha256: "AB".repeat(32) }, /64 lowercase hex/],
    [{ version: "  " }, /is empty/],
  ]) assert.throws(() => validateRow({ ...row, ...change }, repo), message);
  assert.throws(() => validateRow([row], repo), /not a JSON object/);
});

test("a hard-linked file in the snapshot is refused", (t) => {
  const { src } = fixture(t);
  linkSync(path.join(src, "README"), path.join(src, "README2"));
  assert.throws(() => buildDeterministicTar(src), /unsupported entry type/);
});

test("the command exits 1 on no rows or no matching component, and 2 without a manifest", (t) => {
  const { repo, row } = fixture(t);
  const rows = path.join(repo, "rows.json");
  const quiet = { log: () => {}, error: () => {} };
  const run = (...extra) => main(["--manifest", rows, "--repo-root", repo, "--out", path.join(repo, "out"), ...extra], quiet);
  writeFileSync(rows, JSON.stringify({ rows: [] }));
  assert.equal(run(), 1);
  writeFileSync(rows, JSON.stringify({ rows: [row] }));
  assert.equal(run(), 0);
  assert.equal(run("--component", "other"), 1);
  // A row that cannot be read is refused even when the component filter would pass it over.
  writeFileSync(rows, JSON.stringify({ rows: [row, null] }));
  assert.equal(run("--component", row.component), 1);
  assert.equal(main([], quiet), 2);
});
