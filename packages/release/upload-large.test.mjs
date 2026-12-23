import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { digestBytes } from "./publication-artifacts.mjs";
import { runLargeUpload } from "./upload-large.mjs";

// R2 objects go up in this process, so a host with no package runner can still upload.
test("a dry run needs no package runner on PATH", async (t) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-upload-test-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, "Artifact.exe");
  writeFileSync(file, "artifact");
  writeFileSync(`${file}.evidence.json`, JSON.stringify({ artifactSha256: digestBytes(Buffer.from("artifact")), sizeBytes: 8 }));

  const artifact = await runLargeUpload([file, "fixture/Artifact.exe", "public", "--evidence", `${file}.evidence.json`], {
    env: { PATH: dir, Path: dir, RIGHT_RELEASE_UPLOAD_DRY_RUN: "1", CLOUDFLARE_API_TOKEN: "dry-run-placeholder" },
  });
  assert.equal(artifact.sizeBytes, 8);
});
