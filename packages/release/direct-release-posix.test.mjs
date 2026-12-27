import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readFileSync, readlinkSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { gunzipSync, gzipSync } from "node:zlib";
import {
  buildChecksums,
  buildReleaseManifest,
  canonicalJson,
  createPortableArchive,
  planPosixBootstrapPublication,
  publishBootstrapPlan,
  renderPosixBootstrap,
  renderPowerShellBootstrap,
  sha256File,
  signReleaseManifestPosix,
  validatePosixBootstrap,
  validatePowerShellBootstrap,
  verifyReleaseManifestPosix,
} from "./direct-bootstrap.mjs";
import { finalizeDirectRelease, resolveDirectReleaseOptions } from "./direct-release-command.mjs";
import { RIGHTRELEASE_MANIFEST_SIGNER } from "./sign-release-manifest.mjs";

const FAKE_CERT_SHA = "a".repeat(64);
const { privateKey: TEST_EC_PRIV, publicKey: TEST_EC_PUB } = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
const TEST_EC_PUB_PEM = TEST_EC_PUB.export({ type: "spki", format: "pem" }).toString();
const TEST_POSIX_SIGNER = Object.freeze({ id: "test-posix-ecdsa-v1", publicKeyPem: TEST_EC_PUB_PEM });

function makeTempDir(prefix) {
  return mkdtempSync(join(tmpdir(), prefix));
}

function makeFakeMaterialize({ signPosix = true } = {}) {
  return ({ outputDir, manifestInput }) => {
    mkdirSync(outputDir, { recursive: true });
    const checksums = buildChecksums(manifestInput.assets);
    const checksumsText = `${canonicalJson(checksums)}\n`;
    writeFileSync(join(outputDir, "checksums.json"), checksumsText);
    const manifest = buildReleaseManifest({
      ...manifestInput,
      checksumsDigest: createHash("sha256").update(checksumsText).digest("hex"),
    });
    const manifestPath = join(outputDir, "release-manifest.json");
    const signaturePath = join(outputDir, "release-manifest.cat");
    writeFileSync(manifestPath, `${canonicalJson(manifest)}\n`);
    writeFileSync(signaturePath, "stub-cat");
    if (signPosix) {
      signReleaseManifestPosix({
        manifestPath,
        signaturePath: join(outputDir, "release-manifest.sig"),
        privateKeyPem: TEST_EC_PRIV,
        keyId: TEST_POSIX_SIGNER.id,
      });
    }
    return {
      manifest,
      manifestPath,
      signaturePath,
      checksums,
      signing: {
        signaturePath,
        signer: { ...RIGHTRELEASE_MANIFEST_SIGNER, certificateSha256: FAKE_CERT_SHA },
      },
    };
  };
}

function makeCleanGitRepo(dir) {
  mkdirSync(dir, { recursive: true });
  writeFileSync(join(dir, "README.md"), "fixture\n");
  writeFileSync(join(dir, ".gitignore"), "dist-out-*\n");
  for (const args of [
    ["init", "-q"],
    ["config", "user.email", "test@example.com"],
    ["config", "user.name", "Test"],
    ["add", "README.md", ".gitignore"],
    ["commit", "-q", "-m", "init"],
  ]) {
    const r = spawnSync("git", args, { cwd: dir, encoding: "utf8" });
    assert.equal(r.status, 0, `git ${args.join(" ")} failed: ${r.stderr}`);
  }
}

function createFakeUnameDir(sys, arch) {
  const dir = makeTempDir("rk-uname-");
  const script = join(dir, "uname");
  writeFileSync(
    script,
    `#!/bin/sh\nif [ "$1" = "-s" ]; then echo "${sys}"; elif [ "$1" = "-m" ]; then echo "${arch}"; else echo "${sys}"; fi\n`,
    { mode: 0o755 },
  );
  return dir;
}

function rawTarEntry({ name, typeflag = "0", linkname = "", content = "" }) {
  const header = Buffer.alloc(512, 0);
  const payload = typeflag === "0" ? Buffer.from(content, "utf8") : Buffer.alloc(0);
  Buffer.from(name, "utf8").copy(header, 0);
  header.write("0000755\0", 100, 8, "ascii");
  header.write("0000000\0", 108, 8, "ascii");
  header.write("0000000\0", 116, 8, "ascii");
  header.write(`${payload.length.toString(8).padStart(11, "0")}\0`, 124, 12, "ascii");
  header.write("00000000000\0", 136, 12, "ascii");
  header.fill(0x20, 148, 156);
  header.write(typeflag, 156, 1, "ascii");
  Buffer.from(linkname, "utf8").copy(header, 157);
  header.write("ustar\0", 257, 6, "ascii");
  header.write("00", 263, 2, "ascii");
  let sum = 0;
  for (let i = 0; i < 512; i += 1) sum += header[i];
  header.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148, 8, "ascii");
  const pad = payload.length ? Buffer.alloc((512 - (payload.length % 512)) % 512, 0) : Buffer.alloc(0);
  return Buffer.concat([header, payload, pad]);
}

function writeRawTarGz(tarPath, entries) {
  const tar = Buffer.concat([...entries.map(rawTarEntry), Buffer.alloc(1024, 0)]);
  writeFileSync(tarPath, gzipSync(tar));
}

function writeSignedFixtureRelease({ dir, version, target, archiveName, archivePath, nativeSignaturePolicy = "manifest-sha256-only", signPosix = true }) {
  mkdirSync(dir, { recursive: true });
  const provName = `provenance-${target}.intoto.jsonl`;
  const sbomName = `sbom-${target}.cdx.json`;
  const provPath = join(dir, provName);
  const sbomPath = join(dir, sbomName);
  writeFileSync(provPath, "{}\n");
  writeFileSync(sbomPath, "{}\n");
  const archiveSha = sha256File(archivePath);
  const cs = {
    schemaVersion: 1,
    algorithm: "sha256",
    assets: {
      [archiveName]: archiveSha,
      [provName]: sha256File(provPath),
      [sbomName]: sha256File(sbomPath),
    },
  };
  const csText = `${canonicalJson(cs)}\n`;
  writeFileSync(join(dir, "checksums.json"), csText);
  const mf = {
    schemaVersion: 1,
    kind: "rightkit-direct-release-manifest",
    product: "legion",
    version,
    tag: `v${version}`,
    sourceCommit: "1234567890abcdef1234567890abcdef12345678",
    minimumBootstrapVersion: "1.0.0",
    checksumsSha256: createHash("sha256").update(csText).digest("hex"),
    assets: [{
      target,
      name: archiveName,
      url: `https://github.com/Orthic-Labs/legion/releases/download/v${version}/${archiveName}`,
      size: statSync(archivePath).size,
      sha256: archiveSha,
      executablePath: "bin/legion",
      nativeSignaturePolicy,
      provenanceName: provName,
      provenanceUrl: `https://github.com/Orthic-Labs/legion/releases/download/v${version}/${provName}`,
      provenanceSha256: sha256File(provPath),
      sbomName,
      sbomUrl: `https://github.com/Orthic-Labs/legion/releases/download/v${version}/${sbomName}`,
      sbomSha256: sha256File(sbomPath),
    }],
  };
  const manifestPath = join(dir, "release-manifest.json");
  writeFileSync(manifestPath, `${canonicalJson(mf)}\n`);
  if (signPosix) {
    signReleaseManifestPosix({
      manifestPath,
      signaturePath: join(dir, "release-manifest.sig"),
      privateKeyPem: TEST_EC_PRIV,
      keyId: TEST_POSIX_SIGNER.id,
    });
  }
  return { manifestPath, manifestSha256: sha256File(manifestPath) };
}

function readTarGzFiles(tarGzPath) {
  const buf = gunzipSync(readFileSync(tarGzPath));
  const files = new Map();
  let pendingPaxPath = null;
  for (let offset = 0; offset + 512 <= buf.length; ) {
    const header = buf.subarray(offset, offset + 512);
    if (header.every((b) => b === 0)) break;
    const readStr = (start, end) => header.subarray(start, end).toString("utf8").replace(/\0.*$/, "");
    const name = readStr(0, 100);
    const prefix = readStr(345, 500);
    const mode = Number.parseInt(readStr(100, 108).trim(), 8);
    const size = Number.parseInt(readStr(124, 136).trim(), 8) || 0;
    const typeflag = String.fromCharCode(header[156]);
    const dataStart = offset + 512;
    const dataEnd = dataStart + size;
    const nextOffset = dataStart + Math.ceil(size / 512) * 512;
    if (typeflag === "x") {
      const pax = buf.subarray(dataStart, dataEnd);
      for (let pos = 0; pos < pax.length; ) {
        const sp = pax.indexOf(0x20, pos);
        if (sp < 0) break;
        const recLen = Number.parseInt(pax.subarray(pos, sp).toString("ascii"), 10);
        if (!Number.isFinite(recLen) || recLen <= 0) break;
        const rec = pax.subarray(sp + 1, pos + recLen - 1).toString("utf8");
        const eq = rec.indexOf("=");
        if (eq > 0 && rec.slice(0, eq) === "path") pendingPaxPath = rec.slice(eq + 1);
        pos += recLen;
      }
    } else {
      const fullName = pendingPaxPath ?? (prefix ? `${prefix}/${name}` : name);
      pendingPaxPath = null;
      if (typeflag === "0" || typeflag === "\0") {
        files.set(fullName, { mode, content: buf.subarray(dataStart, dataEnd).toString("utf8") });
      }
    }
    offset = nextOffset;
  }
  return files;
}

test("createPortableArchive writes deterministic .tar.gz with explicit 0755 bits, long non-ASCII PAX paths, and refuses symlinks", () => {
  const dir = makeTempDir("rk-targz-");
  try {
    const src = join(dir, "payload");
    const longNonAsciiDir = join(src, "share", "日本語".repeat(20));
    mkdirSync(join(src, "bin"), { recursive: true });
    mkdirSync(longNonAsciiDir, { recursive: true });
    const binFile = join(src, "bin", "legion");
    const helperFile = join(src, "helper-tool");
    const unicodeFile = join(longNonAsciiDir, "ノート-émoji-テスト.txt");
    writeFileSync(binFile, "#!/bin/sh\necho hi\n", { mode: 0o644 });
    writeFileSync(helperFile, "#!/bin/sh\necho helper\n", { mode: 0o644 });
    writeFileSync(unicodeFile, "hello unicode\n", { mode: 0o644 });
    chmodSync(binFile, 0o644);
    chmodSync(helperFile, 0o644);

    const out1 = join(dir, "out1.tar.gz");
    const out2 = join(dir, "out2.tar.gz");
    const r1 = createPortableArchive({ sourceDir: src, outputPath: out1, executablePaths: ["helper-tool"] });
    const r2 = createPortableArchive({ sourceDir: src, outputPath: out2, executablePaths: ["helper-tool"] });
    assert.equal(r1.sha256, r2.sha256, "deterministic tar.gz hashes must match");

    const unicodeRel = `share/${"日本語".repeat(20)}/ノート-émoji-テスト.txt`;
    const tarEntries = readTarGzFiles(out1);
    assert.equal(tarEntries.get("bin/legion")?.mode, 0o755);
    assert.equal(tarEntries.get("helper-tool")?.mode, 0o755);
    assert.equal(tarEntries.get(unicodeRel)?.mode, 0o644);
    assert.equal(tarEntries.get(unicodeRel)?.content, "hello unicode\n");

    const extracted = join(dir, "extracted");
    mkdirSync(extracted, { recursive: true });
    // Relative archive/output args with cwd avoid GNU tar treating Windows drive letters (C:) as remote hosts.
    // Windows' own tar cannot name a file outside the machine's code page, so there Git's tar reads the archive.
    const gitTools = "C:\\Program Files\\Git\\usr\\bin";
    const [tar, env] = process.platform === "win32" ? [join(gitTools, "tar.exe"), { ...process.env, PATH: `${gitTools};${process.env.PATH}` }] : ["tar", process.env];
    const untar = spawnSync(tar, ["-xzf", "out1.tar.gz", "-C", "extracted"], { cwd: dir, encoding: "utf8", env });
    assert.equal(untar.status, 0, untar.stderr);
    assert.equal(readFileSync(join(extracted, "bin", "legion"), "utf8"), "#!/bin/sh\necho hi\n");
    assert.equal(readFileSync(join(extracted, "helper-tool"), "utf8"), "#!/bin/sh\necho helper\n");
    const extractedUnicode = join(extracted, "share", "日本語".repeat(20), "ノート-émoji-テスト.txt");
    if (process.platform !== "win32") {
      assert.equal(statSync(join(extracted, "bin", "legion")).mode & 0o777, 0o755);
      assert.equal(statSync(join(extracted, "helper-tool")).mode & 0o777, 0o755);
      assert.equal(statSync(extractedUnicode).mode & 0o777, 0o644);
    }
    assert.equal(readFileSync(extractedUnicode, "utf8"), "hello unicode\n");

    let createdSymlink = false;
    try {
      symlinkSync("helper-tool", join(src, "any-symlink"));
      createdSymlink = true;
    } catch (error) {
      if (process.platform !== "win32" || (error?.code !== "EPERM" && error?.code !== "EACCES")) throw error;
    }
    if (createdSymlink) {
      assert.throws(
        () => createPortableArchive({ sourceDir: src, outputPath: join(dir, "bad.tar.gz") }),
        /refuses symlink entry/,
      );
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("resolveDirectReleaseOptions enforces .tar.gz (rejects .tar.xz) for macOS/Linux and .zip for Windows", () => {
  const base = {
    version: "1.0.6",
    directRelease: {
      product: "legion",
      repository: "Orthic-Labs/legion",
      minimumBootstrapVersion: "1.0.0",
      bootstrapVersion: "1.0.6",
      assets: [
        { target: "linux-x86_64", name: "legion-1.0.6-linux-x86_64.tar.xz", archive: "dist/legion-1.0.6-linux-x86_64.tar.xz", executablePath: "bin/legion", nativeSignaturePolicy: "manifest-sha256-only" },
      ],
      bootstrap: { installRootSubdir: "Orthic Labs/Legion", executablePath: "bin/legion.exe", activationArgs: ["setup"], statusArgs: ["status"], expectedStatusKind: "legion-status" },
    },
  };
  assert.throws(() => resolveDirectReleaseOptions(base), /not \.tar\.xz/);

  base.directRelease.assets = [
    { target: "windows-x86_64", name: "legion-1.0.6-windows-x86_64.tar.gz", archive: "dist/legion.tar.gz", executablePath: "bin/legion.exe", nativeSignaturePolicy: "authenticode-valid" },
  ];
  assert.throws(() => resolveDirectReleaseOptions(base), /Windows direct-release archives must use \.zip/);

  base.directRelease.assets = [
    { target: "linux-x86_64", name: "legion-1.0.6-linux-x86_64.tar.gz", archive: "dist/legion-1.0.6-linux-x86_64.tar.gz", executablePath: "bin/legion", nativeSignaturePolicy: "manifest-sha256-only" },
    { target: "macos-arm64", name: "legion-1.0.6-macos-arm64.tar.gz", archive: "dist/legion-1.0.6-macos-arm64.tar.gz", executablePath: "bin/legion", nativeSignaturePolicy: "developer-id-notarized" },
    { target: "windows-x86_64", name: "legion-1.0.6-windows-x86_64.zip", archive: "dist/legion-1.0.6-windows-x86_64.zip", executablePath: "bin/legion.exe", nativeSignaturePolicy: "authenticode-valid" },
  ];
  base.directRelease.bootstrap.postSwapArgs = ["setup", "install"];
  const resolved = resolveDirectReleaseOptions(base);
  assert.equal(resolved.assets.length, 3);
  assert.deepEqual(resolved.bootstrap.postSwapArgs, ["setup", "install"]);
});

test("renderPowerShellBootstrap preserves canonical output without postSwapArgs and validates with postSwapArgs", () => {
  const baseArgs = {
    product: "legion",
    repository: "Orthic-Labs/legion",
    bootstrapVersion: "1.0.6",
    acceptedManifestSigners: [{ ...RIGHTRELEASE_MANIFEST_SIGNER, certificateSha256: FAKE_CERT_SHA }],
    installRootSubdir: "Orthic Labs/Legion",
    executablePath: "bin/legion.exe",
    activationArgs: ["activate"],
    statusArgs: ["status"],
    expectedStatusKind: "legion-status",
  };
  const withoutHook = renderPowerShellBootstrap(baseArgs);
  assert.equal(withoutHook.includes("Post-swap hook failed"), false);
  assert.deepEqual(validatePowerShellBootstrap(withoutHook, { product: "legion" }), { valid: true, errors: [] });

  const withHook = renderPowerShellBootstrap({ ...baseArgs, postSwapArgs: ["setup", "install"] });
  assert.equal(withHook.includes("Post-swap hook failed"), true);
  assert.deepEqual(validatePowerShellBootstrap(withHook, { product: "legion" }), { valid: true, errors: [] });

  // The wait for a running program stands before the switch, only where the product asks for it.
  assert.equal(withoutHook.includes("waiting for"), false);
  const waits = renderPowerShellBootstrap({ ...baseArgs, windowsSwitchWaitSeconds: 60 });
  assert.ok(waits.indexOf("AddSeconds(60)") > waits.indexOf("SBOM checksum mismatch") && waits.indexOf("AddSeconds(60)") < waits.indexOf("$PriorDetached = $true"));
  assert.deepEqual(validatePowerShellBootstrap(waits, { product: "legion" }), { valid: true, errors: [] });
  assert.throws(() => renderPowerShellBootstrap({ ...baseArgs, windowsSwitchWaitSeconds: -1 }), /windowsSwitchWaitSeconds/);
});

test("renderPosixBootstrap hides GITHUB_TOKEN from argv, passes sh -n, detects tampering, and plans R2 publication", () => {
  const dir = makeTempDir("rk-posix-boot-");
  try {
    const script = renderPosixBootstrap({
      product: "legion",
      repository: "Orthic-Labs/legion",
      bootstrapVersion: "1.0.6",
      installRootSubdir: "Orthic Labs/Legion",
      executablePath: "bin/legion",
      acceptedPosixManifestSigners: [TEST_POSIX_SIGNER],
      postSwapArgs: ["setup", "install", "--root", "{installRoot}", "--version", "{version}"],
      statusArgs: ["status", "--json"],
      healthAssertions: [
        { path: "kind", equals: "legion-status" },
        { path: "version", equals: "{version}" },
        { path: "ok", equals: true },
        { path: "harnesses", minCount: 1 },
      ],
      allowLocalReleaseRoot: true,
    });
    assert.equal(script.includes('-H "Authorization:'), false, "GITHUB_TOKEN must not be in curl argv");
    assert.equal(script.includes('--header="Authorization:'), false, "GITHUB_TOKEN must not be in wget argv");
    assert.equal(script.includes('curl -fsSL --connect-timeout 10 -K "$_cfg"'), true);
    // One of GitHub's download addresses did not answer on 23 December 2026 and each file waited 75 s on it: every download gives up on a connect.
    assert.equal(script.match(/\bcurl -fsSL (?!--connect-timeout 10 )/g), null);
    assert.equal(script.match(/\bwget -q (?!-T 20 )/g), null);
    assert.equal(script.includes('WGETRC="$_cfg" wget'), true);
    assert.deepEqual(
      validatePosixBootstrap(script, { product: "legion", allowLocalReleaseRoot: true, acceptedPosixSignerIds: [TEST_POSIX_SIGNER.id] }),
      { valid: true, errors: [] },
    );
    assert.equal(validatePosixBootstrap(`${script}# extra\n`, { product: "legion" }).valid, false);
    assert.equal(validatePosixBootstrap(script.replace("Post-swap hook failed", "Post-swap hook ok"), { product: "legion" }).valid, false);

    const scriptPath = join(dir, "install.sh");
    writeFileSync(scriptPath, script, { mode: 0o755 });
    const syntax = spawnSync("sh", ["-n", scriptPath], { encoding: "utf8" });
    assert.equal(syntax.status, 0, `sh -n failed:\n${syntax.stderr}`);

    const plan = planPosixBootstrapPublication({ product: "legion", bootstrapVersion: "1.0.6", scriptPath });
    assert.equal(plan.stableKey, "legion/install.sh");
    assert.equal(plan.versionedKey, "legion/versions/1.0.6/install.sh");

    const store = new Map();
    const r2 = {
      put(bucket, key, file) { store.set(`${bucket}/${key}`, readFileSync(file)); },
      get(bucket, key, dest) { writeFileSync(dest, store.get(`${bucket}/${key}`)); },
    };
    const published = publishBootstrapPlan(plan, r2, { verificationPath: join(dir, "verify.sh") });
    assert.equal(published.verified, true);
    assert.equal(store.has("rightapps-downloads/legion/install.sh"), true);
    assert.equal(store.has("rightapps-downloads/legion/versions/1.0.6/install.sh"), true);

    const manifestPath = join(dir, "manifest.json");
    const sigPath = join(dir, "manifest.sig");
    writeFileSync(manifestPath, '{"ok":true}\n');
    signReleaseManifestPosix({ manifestPath, signaturePath: sigPath, privateKeyPem: TEST_EC_PRIV, keyId: TEST_POSIX_SIGNER.id });
    assert.equal(verifyReleaseManifestPosix({ manifestPath, signaturePath: sigPath, publicKeyPem: TEST_EC_PUB_PEM }), true);
    writeFileSync(manifestPath, '{"ok":false}\n');
    assert.equal(verifyReleaseManifestPosix({ manifestPath, signaturePath: sigPath, publicKeyPem: TEST_EC_PUB_PEM }), false);

    // Reject statusArgs without health assertions and reject Ed25519 keys unsupported by openssl dgst -sha256
    assert.throws(() => renderPosixBootstrap({
      product: "legion",
      repository: "Orthic-Labs/legion",
      bootstrapVersion: "1.0.6",
      installRootSubdir: "Orthic Labs/Legion",
      executablePath: "bin/legion",
      statusArgs: ["status"],
    }), /expectedStatusKind or product-specific healthAssertions is required/);

    const { publicKey: edPub } = generateKeyPairSync("ed25519");
    assert.throws(() => renderPosixBootstrap({
      product: "legion",
      repository: "Orthic-Labs/legion",
      bootstrapVersion: "1.0.6",
      installRootSubdir: "Orthic Labs/Legion",
      executablePath: "bin/legion",
      acceptedPosixManifestSigners: [{ id: "bad-ed", publicKeyPem: edPub.export({ type: "spki", format: "pem" }).toString() }],
    }), /must use an EC or RSA key/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("install.sh end-to-end: signed manifest verification, healthAssertions, rollback, pre-extraction symlink/hardlink/traversal refusal, and hash-pinned fail-closed mode", () => {
  const dir = makeTempDir("rk-e2e-posix-");
  const unameDir = createFakeUnameDir("Linux", "x86_64");
  const envWithLinuxUname = { ...process.env, PATH: `${unameDir}:${process.env.PATH}` };
  try {
    const repoDir = join(dir, "repo");
    makeCleanGitRepo(repoDir);
    const installRoot = join(dir, "install-root");
    const hookLog = join(dir, "hook.log");

    const buildRelease = (version, { failPostSwap = false, badHealth = false } = {}) => {
      const stageDir = join(dir, `stage-${version}`);
      mkdirSync(join(stageDir, "bin"), { recursive: true });
      const healthPayload = badHealth
        ? `{"kind":"legion-status","status":"broken","version":"${version}","ok":false,"harnesses":[]}`
        : `{"kind":"legion-status","status":"complete","version":"${version}","ok":true,"harnesses":["claude"]}`;
      const binScript = [
        "#!/bin/sh",
        "set -eu",
        `if [ "$1" = "status" ]; then printf '%s\\n' '${healthPayload}'; exit 0; fi`,
        `printf '%s|%s\\n' "${version}" "$*" >> ${JSON.stringify(hookLog)}`,
        failPostSwap ? 'if [ "$1" = "setup" ]; then exit 42; fi' : "",
        "exit 0",
      ].join("\n") + "\n";
      writeFileSync(join(stageDir, "bin", "legion"), binScript, { mode: 0o644 });
      const outInside = join(repoDir, `dist-out-${version}`);
      mkdirSync(outInside, { recursive: true });
      const archiveName = `legion-${version}-linux-x86_64.tar.gz`;
      createPortableArchive({ sourceDir: stageDir, outputPath: join(outInside, archiveName), executablePaths: ["bin/legion"] });
      const outcome = finalizeDirectRelease({
        appRoot: repoDir,
        repoRoot: repoDir,
        materialize: makeFakeMaterialize({ signPosix: false }),
        posixManifestSigner: { privateKeyPem: TEST_EC_PRIV, keyId: TEST_POSIX_SIGNER.id },
        config: {
          version,
          directRelease: {
            product: "legion",
            repository: "Orthic-Labs/legion",
            minimumBootstrapVersion: "1.0.0",
            bootstrapVersion: "1.0.6",
            outputDir: `dist-out-${version}`,
            assets: [{
              target: "linux-x86_64",
              name: archiveName,
              archive: `dist-out-${version}/${archiveName}`,
              executablePath: "bin/legion",
              nativeSignaturePolicy: "manifest-sha256-only",
            }],
            bootstrap: {
              installRootSubdir: "Orthic Labs/Legion",
              executablePath: "bin/legion",
              acceptedPosixManifestSigners: [TEST_POSIX_SIGNER],
              postSwapArgs: ["setup", "install", "--root", "{installRoot}", "--version", "{version}"],
              statusArgs: ["status", "--json"],
              healthAssertions: [
                { path: "kind", equals: "legion-status" },
                { path: "status", equals: "complete" },
                { path: "version", equals: "{version}" },
                { path: "ok", equals: true },
                { path: "harnesses", minCount: 1 },
              ],
              allowLocalReleaseRoot: true,
            },
          },
        },
      });
      return { releaseDir: outInside, outcome };
    };

    const r100 = buildRelease("1.0.0");
    assert.ok(r100.outcome.posixScriptPath && existsSync(r100.outcome.posixScriptPath));
    assert.ok(r100.outcome.posixSignaturePath && existsSync(r100.outcome.posixSignaturePath));
    assert.equal(
      verifyReleaseManifestPosix({
        manifestPath: join(r100.releaseDir, "release-manifest.json"),
        signaturePath: r100.outcome.posixSignaturePath,
        publicKeyPem: TEST_EC_PUB_PEM,
      }),
      true,
    );
    const shSyntax = spawnSync("sh", ["-n", r100.outcome.posixScriptPath], { encoding: "utf8" });
    assert.equal(shSyntax.status, 0, `generated install.sh syntax failed:\n${shSyntax.stderr}`);

    // Live POSIX install.sh symlink/rollback runs require POSIX ln -s semantics (Windows uses install.ps1).
    if (process.platform === "win32") return;

    // 1. Fresh install verifies ECDSA manifest sig, checksums, runs postSwapArgs, and checks healthAssertions
    const run1 = spawnSync("sh", [r100.outcome.posixScriptPath, "--release-root", r100.releaseDir, "--root", installRoot, "--non-interactive"], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.equal(run1.status, 0, `fresh install failed:\n${run1.stdout}\n${run1.stderr}`);
    assert.equal(lstatSync(join(installRoot, "current")).isSymbolicLink(), true);
    assert.equal(readlinkSync(join(installRoot, "current")), "versions/1.0.0");
    assert.match(readFileSync(hookLog, "utf8"), /1\.0\.0\|setup install --root .* --version 1\.0\.0/);

    // 2. Tampered manifest is refused by ECDSA signature check
    const forgedDir = join(dir, "forged-manifest");
    mkdirSync(forgedDir, { recursive: true });
    for (const f of ["release-manifest.json", "release-manifest.sig", "checksums.json"]) {
      copyFileSync(join(r100.releaseDir, f), join(forgedDir, f));
    }
    writeFileSync(join(forgedDir, "release-manifest.json"), `${readFileSync(join(forgedDir, "release-manifest.json"), "utf8")} `);
    const forgedRun = spawnSync("sh", [r100.outcome.posixScriptPath, "--release-root", forgedDir, "--root", join(dir, "forged-install")], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(forgedRun.status, 0);
    assert.match(forgedRun.stderr, /Release manifest signature is invalid/);

    // 3. Hash-pinned bootstrap (no acceptedPosixManifestSigners) fails closed without --manifest-sha256 and passes with exact pin
    const hashPinnedScript = join(dir, "hash-pinned-install.sh");
    writeFileSync(hashPinnedScript, renderPosixBootstrap({
      product: "legion",
      repository: "Orthic-Labs/legion",
      bootstrapVersion: "1.0.6",
      installRootSubdir: "Orthic Labs/Legion",
      executablePath: "bin/legion",
      allowLocalReleaseRoot: true,
    }), { mode: 0o755 });
    const unpinnedRun = spawnSync("sh", [hashPinnedScript, "--release-root", r100.releaseDir, "--root", join(dir, "unpinned-install")], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(unpinnedRun.status, 0);
    assert.match(unpinnedRun.stderr, /Release manifest signature or --manifest-sha256 is required/);
    const exactPin = sha256File(join(r100.releaseDir, "release-manifest.json"));
    const pinnedRun = spawnSync("sh", [hashPinnedScript, "--release-root", r100.releaseDir, "--root", join(dir, "pinned-install"), "--manifest-sha256", exactPin], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.equal(pinnedRun.status, 0, pinnedRun.stderr);

    // 4. Upgrade 1.0.0 -> 1.0.1 with --no-post-swap
    const r101 = buildRelease("1.0.1");
    const logBefore = readFileSync(hookLog, "utf8");
    const run2 = spawnSync("sh", [r101.outcome.posixScriptPath, "--release-root", r101.releaseDir, "--root", installRoot, "--no-post-swap"], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.equal(run2.status, 0, run2.stderr);
    assert.equal(readlinkSync(join(installRoot, "current")), "versions/1.0.1");
    assert.equal(readFileSync(hookLog, "utf8"), logBefore);

    // 5. Downgrade 1.0.1 -> 1.0.0 refused without --allow-downgrade
    const downRefused = spawnSync("sh", [r100.outcome.posixScriptPath, "--release-root", r100.releaseDir, "--root", installRoot], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(downRefused.status, 0);
    assert.match(downRefused.stderr, /Downgrade requires --allow-downgrade/);

    // 6. Failed postSwapArgs on 1.0.2 rolls back current -> 1.0.1 and re-runs 1.0.1 postSwapArgs
    const r102 = buildRelease("1.0.2", { failPostSwap: true });
    const failSwap = spawnSync("sh", [r102.outcome.posixScriptPath, "--release-root", r102.releaseDir, "--root", installRoot], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(failSwap.status, 0);
    assert.match(failSwap.stderr, /Post-swap hook failed/);
    assert.equal(readlinkSync(join(installRoot, "current")), "versions/1.0.1");
    assert.equal(existsSync(join(installRoot, "versions", "1.0.2")), false);
    assert.match(readFileSync(hookLog, "utf8").trim().split("\n").at(-1), /^1\.0\.1\|setup install .* --version 1\.0\.1$/);

    // 7. Failing healthAssertions on 1.0.3 (even though status exits 0) rolls back current -> 1.0.1
    const r103 = buildRelease("1.0.3", { badHealth: true });
    const failHealth = spawnSync("sh", [r103.outcome.posixScriptPath, "--release-root", r103.releaseDir, "--root", installRoot], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(failHealth.status, 0);
    assert.match(failHealth.stderr, /Health assertion failed/);
    assert.equal(readlinkSync(join(installRoot, "current")), "versions/1.0.1");
    assert.equal(existsSync(join(installRoot, "versions", "1.0.3")), false);

    // 8. Pre-extraction symlink-escape archive (signed manifest + valid checksums!) is refused BEFORE writing outside staging
    const symEscapeTarget = join(dir, "outside-victim");
    mkdirSync(symEscapeTarget, { recursive: true });
    const symDir = join(dir, "symlink-attack");
    mkdirSync(symDir, { recursive: true });
    const symTar = join(symDir, "legion-1.0.4-linux-x86_64.tar.gz");
    writeRawTarGz(symTar, [
      { name: "escape", typeflag: "2", linkname: symEscapeTarget },
      { name: "escape/pwned.txt", typeflag: "0", content: "pwned\n" },
    ]);
    writeSignedFixtureRelease({ dir: symDir, version: "1.0.4", target: "linux-x86_64", archiveName: "legion-1.0.4-linux-x86_64.tar.gz", archivePath: symTar });
    const symRun = spawnSync("sh", [r101.outcome.posixScriptPath, "--release-root", symDir, "--root", join(dir, "sym-install")], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(symRun.status, 0);
    assert.match(symRun.stderr, /Archive link or special entry is refused/);
    assert.equal(existsSync(join(symEscapeTarget, "pwned.txt")), false, "symlink attack must NEVER write outside staging");

    // 9. Pre-extraction hardlink archive is refused BEFORE extraction
    const hlDir = join(dir, "hardlink-attack");
    mkdirSync(hlDir, { recursive: true });
    const hlTar = join(hlDir, "legion-1.0.5-linux-x86_64.tar.gz");
    writeRawTarGz(hlTar, [
      { name: "bin/legion", typeflag: "0", content: "#!/bin/sh\n" },
      { name: "bin/hl", typeflag: "1", linkname: "bin/legion" },
    ]);
    writeSignedFixtureRelease({ dir: hlDir, version: "1.0.5", target: "linux-x86_64", archiveName: "legion-1.0.5-linux-x86_64.tar.gz", archivePath: hlTar });
    const hlRun = spawnSync("sh", [r101.outcome.posixScriptPath, "--release-root", hlDir, "--root", join(dir, "hl-install")], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(hlRun.status, 0);
    assert.match(hlRun.stderr, /Archive link or special entry is refused/);

    // 10. Path-traversal archive (signed manifest + valid checksums) is refused BEFORE extraction
    const travDir = join(dir, "traversal");
    mkdirSync(travDir, { recursive: true });
    const travTar = join(travDir, "legion-1.0.6-linux-x86_64.tar.gz");
    writeRawTarGz(travTar, [{ name: "../escaped.txt", typeflag: "0", content: "boom" }]);
    writeSignedFixtureRelease({ dir: travDir, version: "1.0.6", target: "linux-x86_64", archiveName: "legion-1.0.6-linux-x86_64.tar.gz", archivePath: travTar });
    const travRun = spawnSync("sh", [r101.outcome.posixScriptPath, "--release-root", travDir, "--root", join(dir, "trav-install")], {
      env: envWithLinuxUname,
      encoding: "utf8",
    });
    assert.notEqual(travRun.status, 0);
    assert.match(travRun.stderr, /Archive path escapes staging root/);
    assert.equal(existsSync(join(dir, "trav-install", "escaped.txt")), false);
  } finally {
    rmSync(dir, { recursive: true, force: true });
    rmSync(unameDir, { recursive: true, force: true });
  }
});

test("install.sh on macOS refuses an unsigned binary and a Developer ID binary without the hardened runtime under developer-id-notarized policy", { skip: process.platform !== "darwin" }, () => {
  const dir = makeTempDir("rk-macos-sig-");
  try {
    const repoDir = join(dir, "repo");
    makeCleanGitRepo(repoDir);
    const arch = process.arch === "arm64" ? "arm64" : "x86_64";
    const target = `macos-${arch}`;

    // 1. Unsigned binary is refused
    const stage = join(dir, "stage");
    mkdirSync(join(stage, "bin"), { recursive: true });
    writeFileSync(join(stage, "bin", "legion"), "#!/bin/sh\necho unsigned\n", { mode: 0o755 });
    const outDir = join(repoDir, "dist-out-mac");
    mkdirSync(outDir, { recursive: true });
    const name = `legion-1.0.6-${target}.tar.gz`;
    createPortableArchive({ sourceDir: stage, outputPath: join(outDir, name), executablePaths: ["bin/legion"] });
    const outcome = finalizeDirectRelease({
      appRoot: repoDir,
      repoRoot: repoDir,
      materialize: makeFakeMaterialize({ signPosix: true }),
      config: {
        version: "1.0.6",
        directRelease: {
          product: "legion",
          repository: "Orthic-Labs/legion",
          minimumBootstrapVersion: "1.0.0",
          bootstrapVersion: "1.0.6",
          outputDir: "dist-out-mac",
          assets: [{ target, name, archive: `dist-out-mac/${name}`, executablePath: "bin/legion", nativeSignaturePolicy: "developer-id-notarized" }],
          bootstrap: { installRootSubdir: "Orthic Labs/Legion", executablePath: "bin/legion", acceptedPosixManifestSigners: [TEST_POSIX_SIGNER], allowLocalReleaseRoot: true },
        },
      },
    });
    const run = spawnSync("sh", [outcome.posixScriptPath, "--release-root", outDir, "--root", join(dir, "mac-install")], { encoding: "utf8" });
    assert.notEqual(run.status, 0);
    assert.match(run.stderr, /Native macOS signature is invalid|Ad-hoc macOS signature is refused|Developer ID Application/);

    // 2. A Developer ID signature without the hardened runtime is refused. The binary is made here (a temp copy of /usr/bin/true signed
    // without `--options runtime`), never read from an installed tool whose signature changes over time. With no Developer ID identity
    // on the host, or one that cannot sign here, this case is skipped.
    const identities = spawnSync("security", ["find-identity", "-v", "-p", "codesigning"], { encoding: "utf8", timeout: 20000 });
    const identity = /^\s*\d+\)\s+([0-9A-F]{40})\s+"Developer ID Application:/m.exec(String(identities.stdout ?? ""))?.[1] ?? null;
    const signedStage = join(dir, "signed-stage");
    mkdirSync(join(signedStage, "bin"), { recursive: true });
    const noRuntimeBin = join(signedStage, "bin", "tool");
    let signedWithoutRuntime = false;
    if (identity && existsSync("/usr/bin/true")) {
      copyFileSync("/usr/bin/true", noRuntimeBin);
      const signed = spawnSync("codesign", ["--force", "--sign", identity, "--timestamp=none", noRuntimeBin], { encoding: "utf8", timeout: 60000 });
      const shown = spawnSync("codesign", ["--display", "--verbose=2", noRuntimeBin], { encoding: "utf8", timeout: 20000 });
      const info = `${shown.stdout}${shown.stderr}`;
      signedWithoutRuntime = signed.status === 0 && info.includes("Authority=Developer ID Application:") && !info.includes("(runtime)");
    }
    if (signedWithoutRuntime) {
      const signedOut = join(repoDir, "dist-out-mac-no-runtime");
      mkdirSync(signedOut, { recursive: true });
      const signedName = `no-runtime-test-1.0.6-${target}.tar.gz`;
      createPortableArchive({ sourceDir: signedStage, outputPath: join(signedOut, signedName), executablePaths: ["bin/tool"] });
      const signedOutcome = finalizeDirectRelease({
        appRoot: repoDir,
        repoRoot: repoDir,
        materialize: makeFakeMaterialize({ signPosix: true }),
        config: {
          version: "1.0.6",
          directRelease: {
            product: "no-runtime-test",
            repository: "Orthic-Labs/legion",
            minimumBootstrapVersion: "1.0.0",
            bootstrapVersion: "1.0.6",
            outputDir: "dist-out-mac-no-runtime",
            assets: [{ target, name: signedName, archive: `dist-out-mac-no-runtime/${signedName}`, executablePath: "bin/tool", nativeSignaturePolicy: "developer-id-notarized" }],
            bootstrap: { installRootSubdir: "Orthic Labs/NoRuntimeTest", executablePath: "bin/tool", acceptedPosixManifestSigners: [TEST_POSIX_SIGNER], allowLocalReleaseRoot: true },
          },
        },
      });
      const noRuntimeRun = spawnSync("sh", [signedOutcome.posixScriptPath, "--release-root", signedOut, "--root", join(dir, "mac-no-runtime-install")], { encoding: "utf8" });
      assert.notEqual(noRuntimeRun.status, 0, "a Developer ID binary without the hardened runtime must be refused under developer-id-notarized policy");
      assert.match(noRuntimeRun.stderr, /macOS binary lacks hardened runtime flag/);
      assert.equal(existsSync(join(dir, "mac-no-runtime-install", "current")), false, "nothing is installed");
    }

    // 3. Real notarized bare Mach-O CLI (current node binary) passes with matching TeamIdentifier and fails with wrong TeamIdentifier
    const realNotarizedBin = process.execPath;
    const csDisplay = spawnSync("codesign", ["--display", "--verbose=2", realNotarizedBin], { encoding: "utf8" });
    const teamMatch = /TeamIdentifier=([A-Z0-9]{10})/.exec(`${csDisplay.stdout}${csDisplay.stderr}`);
    if (teamMatch && `${csDisplay.stdout}${csDisplay.stderr}`.includes("(runtime)")) {
      const teamId = teamMatch[1];
      const wrongTeamId = teamId === "6KLGD3LLKF" ? "HX7739G8FX" : "6KLGD3LLKF";
      const okStage = join(dir, "notarized-stage");
      mkdirSync(join(okStage, "bin"), { recursive: true });
      copyFileSync(realNotarizedBin, join(okStage, "bin", "tool"));
      const okOut = join(repoDir, "dist-out-mac-notarized");
      mkdirSync(okOut, { recursive: true });
      const okName = `notarized-test-1.0.6-${target}.tar.gz`;
      createPortableArchive({ sourceDir: okStage, outputPath: join(okOut, okName), executablePaths: ["bin/tool"] });
      const okOutcome = finalizeDirectRelease({
        appRoot: repoDir,
        repoRoot: repoDir,
        materialize: makeFakeMaterialize({ signPosix: false }),
        posixManifestSigner: { privateKeyPem: TEST_EC_PRIV, keyId: TEST_POSIX_SIGNER.id },
        config: {
          version: "1.0.6",
          directRelease: {
            product: "notarized-test",
            repository: "Orthic-Labs/legion",
            minimumBootstrapVersion: "1.0.0",
            bootstrapVersion: "1.0.6",
            outputDir: "dist-out-mac-notarized",
            assets: [{ target, name: okName, archive: `dist-out-mac-notarized/${okName}`, executablePath: "bin/tool", nativeSignaturePolicy: "developer-id-notarized" }],
            bootstrap: { installRootSubdir: "Orthic Labs/NotarizedTest", executablePath: "bin/tool", acceptedPosixManifestSigners: [TEST_POSIX_SIGNER], macosTeamId: teamId, postSwapArgs: ["--version"], allowLocalReleaseRoot: true },
          },
        },
      });
      assert.ok(okOutcome.posixSignaturePath && existsSync(okOutcome.posixSignaturePath));
      const okRoot = join(dir, "mac-notarized-install");
      const okRun = spawnSync("sh", [okOutcome.posixScriptPath, "--release-root", okOut, "--root", okRoot], { encoding: "utf8" });
      assert.equal(okRun.status, 0, `real notarized bare Mach-O install failed:\n${okRun.stdout}\n${okRun.stderr}`);
      assert.equal(readlinkSync(join(okRoot, "current")), "versions/1.0.6");

      const wrongTeamScript = join(dir, "wrong-team-install.sh");
      writeFileSync(wrongTeamScript, renderPosixBootstrap({
        product: "notarized-test",
        repository: "Orthic-Labs/legion",
        bootstrapVersion: "1.0.6",
        installRootSubdir: "Orthic Labs/NotarizedTest",
        executablePath: "bin/tool",
        acceptedPosixManifestSigners: [TEST_POSIX_SIGNER],
        macosTeamId: wrongTeamId,
        allowLocalReleaseRoot: true,
      }), { mode: 0o755 });
      const badTeamRun = spawnSync("sh", [wrongTeamScript, "--release-root", okOut, "--root", join(dir, "mac-badteam-install")], { encoding: "utf8" });
      assert.notEqual(badTeamRun.status, 0);
      assert.match(badTeamRun.stderr, /TeamIdentifier mismatch/);
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
