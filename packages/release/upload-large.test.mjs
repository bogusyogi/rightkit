import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { unmanagedEnv } from "./test-support/unmanaged-env.mjs";
import { scratchHome, withoutCredentials } from "./test-support/scratch-env.mjs";
import { digestBytes } from "./publication-artifacts.mjs";
import { runLargeUpload } from "./upload-large.mjs";
import { uploadVerifiedR2File } from "./r2-verified-upload.mjs";
import { readFileSync } from "node:fs";

const uploader = fileURLToPath(new URL("./upload-large.mjs", import.meta.url));

function fixtureFile() {
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-upload-test-"));
  const file = path.join(dir, "Artifact.exe");
  writeFileSync(file, "artifact");
  return file;
}

function evidenceFor(file) {
  const evidence = `${file}.evidence.json`;
  writeFileSync(evidence, JSON.stringify({ artifactSha256: digestBytes(readFileSync(file)) }));
  return evidence;
}
// The uploader runs under a scratch home with none of this shell's credentials; pnpm is the real one.
const childEnv = { ...withoutCredentials(process.env), ...scratchHome() };
function run(bucket) {
  const file = fixtureFile();
  return spawnSync(process.execPath, [uploader, file, "fixture/updates/windows/current/Artifact.exe", bucket, "--evidence", evidenceFor(file)], {
    encoding: "utf8",
    env: unmanagedEnv(childEnv, { RIGHT_RELEASE_UPLOAD_DRY_RUN: "1" }),
  });
}

test("uploads public artifacts through wrangler remote R2 downloads bucket", () => {
  const result = run("public");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /wrangler r2 object put rightapps-downloads\/fixture\/updates\/windows\/current\/Artifact\.exe/);
  assert.match(result.stdout, /--remote/);
  assert.doesNotMatch(result.stdout, /workers\.dev|multipart|heardright-models/i);
});

test("uploads private artifacts through wrangler remote R2 updates bucket", () => {
  const result = run("private");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /wrangler r2 object put rightapps-updates\/fixture\/updates\/windows\/current\/Artifact\.exe/);
  assert.match(result.stdout, /--remote/);
});

test("refuses unknown bucket aliases", () => {
  const result = run("random");
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /expected public\|private/);
});

const hostHasPnpm = (() => {
  const probe = spawnSync("pnpm", ["--version"], { env: unmanagedEnv(childEnv),stdio: "ignore", shell: process.platform === "win32", windowsHide: true });
  return !probe.error && probe.status === 0;
})();

test("resolves a real package runner for wrangler on this machine", { skip: hostHasPnpm ? false : "pnpm is not installed on this host" }, () => {
  const result = run("public");
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /^runner: pnpm dlx$/m);
});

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

for (const entry of ["upload-large", "pub-upload"]) {
  test(`${entry}: unsealed CLI input refused`, () => {
    const result = spawnSync(process.execPath, [path.join(path.dirname(uploader), `${entry}.mjs`), fixtureFile(), "fixture/file", "public"], { encoding: "utf8", env: { ...childEnv, RIGHT_RELEASE_UPLOAD_DRY_RUN: "1" } });
    assert.notEqual(result.status, 0); assert.match(result.stderr, /seal or hash evidence is required/);
  });
}

// The R2 service stood in for at the network edge: token verification, the S3 PUT and the GET that reads it back.
function fakeR2({ file, mode }) {
  const requests = [];
  let stored;
  const fetchImpl = async (url, { method = "GET", body } = {}) => {
    requests.push({ method, url: String(url) });
    if (String(url).startsWith("https://api.cloudflare.com/")) return Response.json({ success: true, result: { id: "fake-key-id", status: "active" } });
    if (method === "PUT") {
      stored = Buffer.from(body);
      if (mode === "swap") writeFileSync(file, "swapped during upload");
      return new Response(null, { status: 200 });
    }
    if (method === "GET") {
      if (mode === "missing readback") return new Response("<Error><Code>NoSuchKey</Code></Error>", { status: 404 });
      return new Response(mode === "wrong readback" ? "wrong" : stored);
    }
    throw new Error(`unexpected request ${method} ${url}`);
  };
  return { fetchImpl, requests, stored: () => stored };
}

for (const mode of ["mismatch", "swap", "happy", "missing readback", "wrong readback"]) {
  test(`verified R2 upload: ${mode}`, async () => {
    const file = fixtureFile();
    const evidence = { sha256: digestBytes(readFileSync(file)) };
    if (mode === "mismatch") writeFileSync(file, "tampered");
    const r2 = fakeR2({ file, mode });
    const upload = uploadVerifiedR2File(file, evidence, "fixture/file", "private", { env: { CLOUDFLARE_API_TOKEN: "fake-token" }, fetchImpl: r2.fetchImpl, sleep: async () => {} });
    if (mode === "mismatch") {
      await assert.rejects(upload, (error) => error.code === "PUBLICATION_HASH_MISMATCH");
      assert.equal(r2.requests.length, 0);
    } else if (mode === "happy" || mode === "swap") {
      assert.equal((await upload).sha256, digestBytes(Buffer.from("artifact")));
      assert.equal(r2.stored().toString(), "artifact", "only the verified bytes are sent");
      assert.deepEqual(r2.requests.filter((request) => !request.url.startsWith("https://api.cloudflare.com/")).map((request) => request.method), ["PUT", "GET"]);
    } else {
      await assert.rejects(upload, (error) => error.code === "PUBLICATION_REMOTE_MISMATCH" && /remote key rightapps-updates\/fixture\/file/.test(error.message));
    }
    assert.equal(r2.requests.some((request) => request.method === "DELETE"), false);
  });
}
