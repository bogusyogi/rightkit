import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

import {
  ALL_APPLICATION_PACKAGES,
  ALL_RESTRICTED_APPLICATION_PACKAGES,
  CHROME_FOR_TESTING_ENV,
  CHROME_FOR_TESTING_ROOT_ENV,
  CHROME_HEADLESS_SHELL_ENV,
  ChromeForTestingDigestMismatchError,
  ChromeForTestingDigestMissingError,
  ChromeForTestingNotFoundError,
  ChromeSandboxAccessError,
  MANAGED_CURRENT_DIR,
  MANAGED_PREVIOUS_DIR,
  PINNED_CHROME_FOR_TESTING,
  REMOVE_ABORTED_CODE,
  assertSafeArchiveMembers,
  chromeForTestingCandidates,
  chromeForTestingPlatform,
  chromeHeadlessShellCandidates,
  closeChromeGracefully,
  findChromeForTesting,
  grantSandboxAccess,
  installChromeForTesting,
  managedChromeForTestingRoot,
  managedExecutable,
  managedHeadlessShellExecutable,
  managedVersions,
  missingSandboxGrants,
  parseProfileScan,
  removeDirInChild,
  resolveChromeForTesting,
  resolveChromeHeadlessShell,
  rootSandboxArgs,
  sandboxAccessProblem,
  sandboxGrantArgs,
  sandboxGrantCommand,
  settleProfileProcesses,
} from "../dist/index.js";

const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const CLI_PATH = path.join(PACKAGE_ROOT, "dist", "cli.js");

// Minimal standard store-mode ZIP builder (no compression, valid CRC32) for testing real archive extraction
// across Windows bsdtar, macOS ditto and Linux unzip without external tooling.
const CRC32_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    table[i] = c >>> 0;
  }
  return table;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC32_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function buildZip(entries) {
  const locals = [];
  const centrals = [];
  let offset = 0;
  for (const { name, data } of entries) {
    const nameBuf = Buffer.from(name, "utf8");
    const body = Buffer.isBuffer(data) ? data : Buffer.from(data, "utf8");
    const sum = crc32(body);

    const local = Buffer.alloc(30 + nameBuf.length);
    local.writeUInt32LE(0x04034b50, 0);
    local.writeUInt16LE(20, 4);
    local.writeUInt16LE(0, 6);
    local.writeUInt16LE(0, 8);
    local.writeUInt16LE(0, 10);
    local.writeUInt16LE(0, 12);
    local.writeUInt32LE(sum, 14);
    local.writeUInt32LE(body.length, 18);
    local.writeUInt32LE(body.length, 22);
    local.writeUInt16LE(nameBuf.length, 26);
    local.writeUInt16LE(0, 28);
    nameBuf.copy(local, 30);
    locals.push(local, body);

    const central = Buffer.alloc(46 + nameBuf.length);
    central.writeUInt32LE(0x02014b50, 0);
    central.writeUInt16LE(20, 4);
    central.writeUInt16LE(20, 6);
    central.writeUInt16LE(0, 8);
    central.writeUInt16LE(0, 10);
    central.writeUInt16LE(0, 12);
    central.writeUInt16LE(0, 14);
    central.writeUInt32LE(sum, 16);
    central.writeUInt32LE(body.length, 20);
    central.writeUInt32LE(body.length, 24);
    central.writeUInt16LE(nameBuf.length, 28);
    central.writeUInt16LE(0, 30);
    central.writeUInt16LE(0, 32);
    central.writeUInt16LE(0, 34);
    central.writeUInt16LE(0, 36);
    central.writeUInt32LE(0, 38);
    central.writeUInt32LE(offset, 42);
    nameBuf.copy(central, 46);
    centrals.push(central);

    offset += local.length + body.length;
  }
  const centralSize = centrals.reduce((n, b) => n + b.length, 0);
  const eocd = Buffer.alloc(22);
  eocd.writeUInt32LE(0x06054b50, 0);
  eocd.writeUInt16LE(0, 4);
  eocd.writeUInt16LE(0, 6);
  eocd.writeUInt16LE(entries.length, 8);
  eocd.writeUInt16LE(entries.length, 10);
  eocd.writeUInt32LE(centralSize, 12);
  eocd.writeUInt32LE(offset, 16);
  eocd.writeUInt16LE(0, 20);
  return Buffer.concat([...locals, ...centrals, eocd]);
}

function makeClock(start = 1_000) {
  let t = start;
  return {
    now: () => t,
    advance: (ms) => { t += ms; },
    sleep: async (ms) => { t += Math.max(0, ms); },
  };
}

function fakeChild(pid = 4242, exitCode = null, signalCode = null) {
  return { pid, exitCode, signalCode };
}

test("rootSandboxArgs adds --no-sandbox only for Linux euid 0 and never duplicates it (0.1.12)", () => {
  assert.deepEqual(rootSandboxArgs("linux", 0, []), ["--no-sandbox"]);
  assert.deepEqual(rootSandboxArgs("linux", 0, ["--disable-gpu"]), ["--no-sandbox"]);
  assert.deepEqual(rootSandboxArgs("linux", 0, ["--no-sandbox"]), []);
  assert.deepEqual(rootSandboxArgs("linux", 1000, []), []);
  assert.deepEqual(rootSandboxArgs("linux", undefined, []), []);
  assert.deepEqual(rootSandboxArgs("darwin", 0, []), []);
  assert.deepEqual(rootSandboxArgs("win32", 0, []), []);
});

test("PINNED_CHROME_FOR_TESTING pins valid HTTPS archives and 64-hex SHA-256 digests", () => {
  assert.match(PINNED_CHROME_FOR_TESTING.version, /^\d+\.\d+\.\d+\.\d+$/);
  const chromePlatforms = PINNED_CHROME_FOR_TESTING.downloads.filter((d) => (d.kind ?? "chrome") === "chrome").map((d) => d.platform);
  assert.deepEqual(chromePlatforms.sort(), ["linux64", "mac-arm64", "mac-x64", "win64"]);
  const headlessPlatforms = PINNED_CHROME_FOR_TESTING.downloads.filter((d) => d.kind === "headless_shell").map((d) => d.platform);
  assert.deepEqual(headlessPlatforms, ["win64"]);
  for (const d of PINNED_CHROME_FOR_TESTING.downloads) {
    assert.ok(d.url.startsWith("https://"), `non-https url: ${d.url}`);
    assert.match(d.sha256 ?? "", /^[0-9a-f]{64}$/);
  }
});

test("managedChromeForTestingRoot, chromeForTestingPlatform and resolution order honour current -> previous -> legacy newest-first", () => {
  assert.equal(chromeForTestingPlatform("darwin", "arm64"), "mac-arm64");
  assert.equal(chromeForTestingPlatform("darwin", "x64"), "mac-x64");
  assert.equal(chromeForTestingPlatform("win32", "x64"), "win64");
  assert.equal(chromeForTestingPlatform("win32", "ia32"), "win32");
  assert.equal(chromeForTestingPlatform("linux", "x64"), "linux64");

  const tempRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-qa-chrome-resolve-")));
  try {
    const managedRoot = path.join(tempRoot, "managed");
    const env = { [CHROME_FOR_TESTING_ROOT_ENV]: managedRoot };
    assert.equal(managedChromeForTestingRoot({ env }), managedRoot);

    fs.mkdirSync(path.join(managedRoot, MANAGED_CURRENT_DIR), { recursive: true });
    fs.mkdirSync(path.join(managedRoot, MANAGED_PREVIOUS_DIR), { recursive: true });
    fs.mkdirSync(path.join(managedRoot, "99.0.0.1"), { recursive: true });
    fs.mkdirSync(path.join(managedRoot, "156.0.8078.47"), { recursive: true });
    fs.mkdirSync(path.join(managedRoot, "155.0.8059.39"), { recursive: true });
    fs.mkdirSync(path.join(managedRoot, "not-a-version"), { recursive: true });

    // managedVersions lists only legacy numeric version folders, newest-first numerically.
    assert.deepEqual(managedVersions({ env }), ["156.0.8078.47", "155.0.8059.39", "99.0.0.1"]);

    const key = chromeForTestingPlatform("linux", "x64");
    const candidates = chromeForTestingCandidates({ env, platform: "linux", arch: "x64", homedir: tempRoot });
    assert.equal(candidates[0], managedExecutable(path.join(managedRoot, MANAGED_CURRENT_DIR), key));
    assert.equal(candidates[1], managedExecutable(path.join(managedRoot, MANAGED_PREVIOUS_DIR), key));
    assert.equal(candidates[2], managedExecutable(path.join(managedRoot, "156.0.8078.47"), key));
    assert.equal(candidates[3], managedExecutable(path.join(managedRoot, "155.0.8059.39"), key));
    assert.equal(candidates[4], managedExecutable(path.join(managedRoot, "99.0.0.1"), key));

    // When nothing exists, resolve throws ChromeForTestingNotFoundError and find returns { reason }.
    assert.throws(
      () => resolveChromeForTesting({ env, platform: "linux", arch: "x64", homedir: tempRoot }),
      (err) => err instanceof ChromeForTestingNotFoundError && err.searched.length > 0,
    );
    const missing = findChromeForTesting({ env, platform: "linux", arch: "x64", homedir: tempRoot });
    assert.equal(missing.path, undefined);
    assert.match(missing.reason ?? "", /Chrome for Testing is not installed/);

    // Creating legacy, then previous, then current, then env, then explicit executablePath verifies precedence.
    const legacyExe = candidates[2];
    fs.mkdirSync(path.dirname(legacyExe), { recursive: true });
    fs.writeFileSync(legacyExe, "");
    assert.equal(resolveChromeForTesting({ env, platform: "linux", arch: "x64", homedir: tempRoot }), legacyExe);

    const prevExe = candidates[1];
    fs.mkdirSync(path.dirname(prevExe), { recursive: true });
    fs.writeFileSync(prevExe, "");
    assert.equal(resolveChromeForTesting({ env, platform: "linux", arch: "x64", homedir: tempRoot }), prevExe);

    const curExe = candidates[0];
    fs.mkdirSync(path.dirname(curExe), { recursive: true });
    fs.writeFileSync(curExe, "");
    assert.equal(resolveChromeForTesting({ env, platform: "linux", arch: "x64", homedir: tempRoot }), curExe);

    const envExe = path.join(tempRoot, "custom-chrome");
    fs.writeFileSync(envExe, "");
    assert.equal(
      resolveChromeForTesting({ env: { ...env, [CHROME_FOR_TESTING_ENV]: envExe }, platform: "linux", arch: "x64", homedir: tempRoot }),
      envExe,
    );

    const explicitExe = path.join(tempRoot, "explicit-chrome");
    fs.writeFileSync(explicitExe, "");
    assert.equal(
      resolveChromeForTesting({ executablePath: explicitExe, env: { ...env, [CHROME_FOR_TESTING_ENV]: envExe } }),
      explicitExe,
    );

    // Missing explicit or env path throws immediately without falling back to managed installs.
    assert.throws(
      () => resolveChromeForTesting({ executablePath: path.join(tempRoot, "nope"), env }),
      ChromeForTestingNotFoundError,
    );
    assert.throws(
      () => resolveChromeForTesting({ env: { ...env, [CHROME_FOR_TESTING_ENV]: path.join(tempRoot, "nope") } }),
      ChromeForTestingNotFoundError,
    );

    // Headless shell resolution mirrors the same order and env variable.
    const hsCandidates = chromeHeadlessShellCandidates({ env, platform: "win32", arch: "x64", homedir: tempRoot });
    const hsCur = hsCandidates[0];
    assert.equal(hsCur, managedHeadlessShellExecutable(path.join(managedRoot, MANAGED_CURRENT_DIR), "win64"));
    fs.mkdirSync(path.dirname(hsCur), { recursive: true });
    fs.writeFileSync(hsCur, "");
    assert.equal(resolveChromeHeadlessShell({ env, platform: "win32", arch: "x64", homedir: tempRoot }), hsCur);
    assert.equal(resolveChromeHeadlessShell({ env: { ...env, [CHROME_HEADLESS_SHELL_ENV]: envExe } }), envExe);
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("assertSafeArchiveMembers accepts valid layouts and blocks traversal, backslashes, drives and foreign roots", () => {
  assertSafeArchiveMembers(["chrome-win64/", "chrome-win64/chrome.exe"], "win64");
  assertSafeArchiveMembers(["chrome-headless-shell-win64/chrome-headless-shell.exe"], "win64", "headless_shell");

  assert.throws(() => assertSafeArchiveMembers([], "win64"), /archive is empty/);
  for (const bad of [
    ["/etc/passwd"],
    ["chrome-win64/../evil.exe"],
    ["chrome-win64\\chrome.exe"],
    ["C:/chrome-win64/chrome.exe"],
    ["chrome-win64/a\0b"],
    ["other-dir/chrome.exe"],
    ["chrome-win64/chrome.exe"],
  ]) {
    const kind = bad[0] === "chrome-win64/chrome.exe" ? "headless_shell" : "chrome";
    assert.throws(() => assertSafeArchiveMembers(bad, "win64", kind), /unsafe archive member/);
  }
});

test("installChromeForTesting refuses missing or mismatched SHA-256 and swaps current -> current.previous atomically", async () => {
  const tempRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-qa-chrome-install-")));
  try {
    const managedRoot = path.join(tempRoot, "managed");
    const env = { [CHROME_FOR_TESTING_ROOT_ENV]: managedRoot };
    const key = chromeForTestingPlatform(process.platform, process.arch);
    let downloadCalled = false;

    // Missing digest throws before download is invoked.
    await assert.rejects(
      () => installChromeForTesting({
        env,
        pin: { version: "156.0.8078.47", downloads: [{ platform: key, url: "https://example.invalid/chrome.zip" }] },
        download: async () => { downloadCalled = true; },
      }),
      (err) => err instanceof ChromeForTestingDigestMissingError && err.code === "CHROME_DIGEST_NOT_PINNED",
    );
    assert.equal(downloadCalled, false);

    // Build a real store-mode zip containing the expected platform executable.
    const exeRel = path.relative(path.join(managedRoot, MANAGED_CURRENT_DIR), managedExecutable(path.join(managedRoot, MANAGED_CURRENT_DIR), key)).replaceAll("\\", "/");
    const zipV1 = buildZip([{ name: exeRel, data: "v1-binary" }]);
    const shaV1 = createHash("sha256").update(zipV1).digest("hex");

    // Wrong digest throws ChromeForTestingDigestMismatchError and leaves no current or staging behind.
    await assert.rejects(
      () => installChromeForTesting({
        env,
        pin: { version: "156.0.0.1", downloads: [{ platform: key, url: "https://example.invalid/v1.zip", sha256: "0".repeat(64) }] },
        download: async (_url, dest) => { fs.writeFileSync(dest, zipV1); },
      }),
      (err) => err instanceof ChromeForTestingDigestMismatchError && err.code === "CHROME_DIGEST_MISMATCH",
    );
    assert.equal(fs.existsSync(path.join(managedRoot, MANAGED_CURRENT_DIR)), false);
    assert.equal(fs.existsSync(path.join(managedRoot, "current.staging")), false);

    // Valid install extracts into current and writes install.json.
    const pinV1 = { version: "156.0.0.1", downloads: [{ platform: key, url: "https://example.invalid/v1.zip", sha256: shaV1 }] };
    const first = await installChromeForTesting({
      env,
      pin: pinV1,
      download: async (_url, dest) => { fs.writeFileSync(dest, zipV1); },
    });
    assert.equal(first.downloaded, true);
    assert.equal(first.version, "156.0.0.1");
    assert.equal(fs.readFileSync(first.executablePath, "utf8"), "v1-binary");

    // Second install with same pin is idempotent (downloaded: false, never calls download).
    let secondDownload = false;
    const second = await installChromeForTesting({
      env,
      pin: pinV1,
      download: async () => { secondDownload = true; },
    });
    assert.equal(second.downloaded, false);
    assert.equal(secondDownload, false);

    // Upgrading to v2 moves v1 to current.previous and installs v2 in current.
    const zipV2 = buildZip([{ name: exeRel, data: "v2-binary" }]);
    const shaV2 = createHash("sha256").update(zipV2).digest("hex");
    const upgrade = await installChromeForTesting({
      env,
      pin: { version: "156.0.0.2", downloads: [{ platform: key, url: "https://example.invalid/v2.zip", sha256: shaV2 }] },
      download: async (_url, dest) => { fs.writeFileSync(dest, zipV2); },
    });
    assert.equal(upgrade.downloaded, true);
    assert.equal(fs.readFileSync(upgrade.executablePath, "utf8"), "v2-binary");
    const prevExe = managedExecutable(path.join(managedRoot, MANAGED_PREVIOUS_DIR), key);
    assert.equal(fs.readFileSync(prevExe, "utf8"), "v1-binary");
  } finally {
    fs.rmSync(tempRoot, { recursive: true, force: true });
  }
});

test("Windows AppContainer sandbox ACL parsing, problem detection and grant verification (0.1.7)", () => {
  // Both symbolic (AC alias + S-1-15-2-2) and hex masks satisfy read+execute.
  assert.deepEqual(missingSandboxGrants("D:(A;OICI;FRFX;;;AC)(A;OICI;0x1200a9;;;S-1-15-2-2)"), []);
  assert.deepEqual(missingSandboxGrants("D:(A;;GA;;;S-1-15-2-1)(A;;GRGX;;;S-1-15-2-2)"), []);

  // Inherit-only (IO), deny (D;), and read-without-execute (FR only) do NOT satisfy the grant.
  assert.deepEqual(
    missingSandboxGrants("D:(A;OICIIO;FRFX;;;AC)(D;;FRFX;;;S-1-15-2-2)(A;;FR;;;S-1-15-2-1)"),
    [ALL_APPLICATION_PACKAGES, ALL_RESTRICTED_APPLICATION_PACKAGES],
  );

  assert.equal(sandboxAccessProblem("C:\\chrome\\chrome.exe", { platform: "linux", readAccessList: () => "D:" }), undefined);
  assert.equal(sandboxAccessProblem("C:\\chrome\\chrome.exe", { platform: "win32", readAccessList: () => undefined }), undefined);

  const err = sandboxAccessProblem("C:\\tools\\chrome-win64\\chrome.exe", {
    platform: "win32",
    readAccessList: () => "D:(A;;FRFX;;;AC)",
  });
  assert.ok(err instanceof ChromeSandboxAccessError);
  assert.equal(err.code, "CHROME_SANDBOX_ACCESS");
  assert.equal(err.directory, "C:\\tools\\chrome-win64");
  assert.deepEqual(err.principals, [ALL_RESTRICTED_APPLICATION_PACKAGES]);
  assert.equal(err.fix, sandboxGrantCommand("C:\\tools\\chrome-win64"));
  assert.deepEqual(sandboxGrantArgs("C:\\dir"), [
    "C:\\dir",
    "/grant",
    `*${ALL_APPLICATION_PACKAGES}:(OI)(CI)(RX)`,
    `*${ALL_RESTRICTED_APPLICATION_PACKAGES}:(OI)(CI)(RX)`,
    "/T",
  ]);

  assert.equal(grantSandboxAccess("C:\\dir", "C:\\dir\\chrome.exe", { platform: "darwin" }), false);
  let ranArgs;
  assert.equal(
    grantSandboxAccess("C:\\dir", "C:\\dir\\chrome.exe", {
      platform: "win32",
      run: (_file, args) => { ranArgs = args; return { status: 0 }; },
      readAccessList: () => "D:(A;;FRFX;;;S-1-15-2-1)(A;;FRFX;;;S-1-15-2-2)",
    }),
    true,
  );
  assert.deepEqual(ranArgs.slice(-2), ["/C", "/Q"]);
  assert.throws(
    () => grantSandboxAccess("C:\\dir", "C:\\dir\\chrome.exe", {
      platform: "win32",
      run: () => ({ status: 5 }),
      readAccessList: () => "D:",
    }),
    /icacls exit 5/,
  );
});

test("parseProfileScan requires completion marker and preserves verified rows beside UNKNOWN rows (0.1.6, 0.1.9)", () => {
  assert.equal(parseProfileScan("1234|133700000000000000\n"), null);
  const parsed = parseProfileScan([
    `1001|133700000000000001`,
    `UNKNOWN|2002`,
    `${process.pid}|133700000000000009`,
    `UNKNOWN|${process.pid}`,
    `malformed-line`,
    `RK_QA_SCAN_COMPLETE`,
  ].join("\r\n"));
  assert.deepEqual(parsed, [
    { pid: 1001, creation: "133700000000000001" },
    { pid: 2002, unknown: true },
  ]);
});

test("settleProfileProcesses separates exiting pids from leaks and marks unknown on failed final scan (0.1.5, 0.1.6)", async () => {
  const clock = makeClock();
  const snapshots = [[101, 102], [102], []];
  let idx = 0;
  const clean = await settleProfileProcesses({
    list: () => snapshots[Math.min(idx++, snapshots.length - 1)],
    boundMs: 2_000,
    pollMs: 250,
    now: clock.now,
    sleep: clock.sleep,
  });
  assert.deepEqual(clean.leftoverPids, []);
  assert.deepEqual(clean.observedExitingPids.sort((a, b) => a - b), [101, 102]);
  assert.equal(clean.unknown, undefined);

  const failClock = makeClock();
  const unknown = await settleProfileProcesses({
    list: () => null,
    boundMs: 500,
    pollMs: 250,
    now: failClock.now,
    sleep: failClock.sleep,
  });
  assert.equal(unknown.unknown, true);
  assert.ok(unknown.scans >= 2);
});

test("closeChromeGracefully enforces escalation, keepProfile, Windows unknown rows, final-scan fallback and profile removal retries", async () => {
  // 1. keepProfile: true leaves profile untouched, still scans, reports profileRemoval: 'not-attempted' & profileRemoved: true (0.2.0).
  {
    const clock = makeClock();
    let removeCalled = false;
    const report = await closeChromeGracefully({
      child: fakeChild(100, 0),
      profileDir: "/tmp/caller-owned",
      keepProfile: true,
      seams: {
        now: clock.now,
        sleep: clock.sleep,
        scanProfile: () => [],
        removeDir: () => { removeCalled = true; },
        exists: () => true,
      },
    });
    assert.equal(removeCalled, false);
    assert.equal(report.step, "already-exited");
    assert.equal(report.exited, true);
    assert.equal(report.profileRemoved, true);
    assert.equal(report.profileRemoval, "not-attempted");
  }

  // 2. POSIX: CDP -> SIGTERM -> SIGKILL; once launcher exits, POSIX does NOT signal group again; surviving pid is leftover (0.1.9).
  {
    const clock = makeClock();
    const child = fakeChild(200);
    const signals = [];
    let cdpCalled = false;
    const report = await closeChromeGracefully({
      child,
      wsEndpoint: "ws://127.0.0.1:9999/devtools/browser/1",
      profileDir: "/tmp/posix-prof",
      graceMs: 500,
      killTimeoutMs: 500,
      settleMs: 500,
      seams: {
        platform: "linux",
        now: clock.now,
        sleep: clock.sleep,
        launcherLiveness: () => (signals.includes("SIGKILL") ? "gone" : "alive"),
        cdpClose: async () => { cdpCalled = true; },
        signalTree: (_c, sig) => {
          signals.push(sig);
          if (sig === "SIGKILL") child.exitCode = 0;
        },
        scanProfile: () => [{ pid: 999 }],
        removeDir: () => {},
        exists: () => false,
      },
    });
    assert.equal(cdpCalled, true);
    assert.deepEqual(signals, ["SIGTERM", "SIGKILL"]);
    assert.equal(report.step, "sigkill");
    assert.equal(report.exited, false);
    assert.deepEqual(report.leftoverPids, [999]);
    assert.equal(report.livenessUnknown, undefined);
  }

  // 3. Windows: skips SIGTERM, kills verified descendants only, never kills unknown rows, sets livenessUnknown (0.1.9).
  {
    const clock = makeClock();
    const child = fakeChild(300, 0);
    const signals = [];
    const killed = [];
    let verifiedAlive = true;
    const report = await closeChromeGracefully({
      child,
      profileDir: "C:\\tmp\\win-prof",
      graceMs: 500,
      killTimeoutMs: 500,
      settleMs: 500,
      seams: {
        platform: "win32",
        now: clock.now,
        sleep: clock.sleep,
        signalTree: (_c, sig) => { signals.push(sig); },
        killProcesses: (procs) => {
          killed.push(...procs.map((p) => p.pid));
          verifiedAlive = false;
        },
        scanProfile: () => (verifiedAlive
          ? [{ pid: 301, creation: "111" }, { pid: 302, unknown: true }]
          : [{ pid: 302, unknown: true }]),
        removeDir: () => {},
        exists: () => false,
      },
    });
    assert.deepEqual(signals, []);
    assert.deepEqual(killed, [301]);
    assert.equal(report.step, "sigkill");
    assert.equal(report.exited, false);
    assert.deepEqual(report.leftoverPids, []);
    assert.equal(report.livenessUnknown, true);
  }

  // 4. Profile removal retries EBUSY and succeeds on the 3rd attempt (0.1.7).
  {
    const clock = makeClock();
    let attempts = 0;
    let present = true;
    const report = await closeChromeGracefully({
      child: fakeChild(400, 0),
      profileDir: "C:\\tmp\\retry-prof",
      profileRemoveMs: 2_000,
      seams: {
        platform: "win32",
        now: clock.now,
        sleep: clock.sleep,
        scanProfile: () => [],
        exists: () => present,
        removeDir: () => {
          attempts += 1;
          if (attempts < 3) throw Object.assign(new Error("busy"), { code: "EBUSY" });
          present = false;
        },
      },
    });
    assert.equal(attempts, 3);
    assert.equal(report.profileRemoved, true);
    assert.equal(report.profileRemoval, "removed");
    assert.equal(report.exited, true);
  }

  // 5. Failed final scan keeps lastKnownProfile leftovers and sets livenessUnknown (0.1.9).
  {
    const clock = makeClock();
    let scanCalls = 0;
    const report = await closeChromeGracefully({
      child: fakeChild(500, 0),
      profileDir: "/tmp/fail-final",
      killTimeoutMs: 0,
      settleMs: 0,
      profileRemoveMs: 0,
      seams: {
        platform: "linux",
        now: clock.now,
        sleep: clock.sleep,
        scanProfile: () => {
          scanCalls += 1;
          return scanCalls === 1 ? [{ pid: 555 }] : null;
        },
        exists: () => true,
      },
    });
    assert.equal(report.exited, false);
    assert.equal(report.livenessUnknown, true);
    assert.deepEqual(report.leftoverPids, [555]);
    assert.equal(report.profileRemoval, "not-attempted");
  }
});

test("removeDirInChild deletes a real directory and terminates cleanly on AbortSignal", async () => {
  const tempDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), "rk-qa-chrome-rm-")));
  const target = path.join(tempDir, "profile");
  fs.mkdirSync(path.join(target, "sub"), { recursive: true });
  fs.writeFileSync(path.join(target, "sub", "data.txt"), "hello");
  try {
    await removeDirInChild(target, 10_000, new AbortController().signal);
    assert.equal(fs.existsSync(target), false);

    // Pre-aborted signal rejects immediately with REMOVE_ABORTED_CODE.
    const preAborted = new AbortController();
    preAborted.abort();
    await assert.rejects(
      () => removeDirInChild(target, 10_000, preAborted.signal),
      (err) => err?.code === REMOVE_ABORTED_CODE,
    );

    // Aborting a running child kills it and rejects with REMOVE_ABORTED_CODE and pid.
    const running = new AbortController();
    const pending = removeDirInChild(
      target,
      10_000,
      running.signal,
      "setTimeout(() => {}, 60000);",
    );
    setTimeout(() => running.abort(), 50);
    await assert.rejects(
      () => pending,
      (err) => err?.code === REMOVE_ABORTED_CODE && Number.isInteger(err.pid) && err.pid > 0,
    );
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
});

test("rightkit-qa-chrome CLI supports list and rejects unknown commands with exit 2", () => {
  const list = spawnSync(process.execPath, [CLI_PATH, "list"], { encoding: "utf8", windowsHide: true });
  assert.equal(list.status, 0, list.stderr);
  assert.match(list.stdout, /current:/);
  assert.match(list.stdout, /previous:/);

  const bad = spawnSync(process.execPath, [CLI_PATH, "unknown-cmd"], { encoding: "utf8", windowsHide: true });
  assert.equal(bad.status, 2);
  assert.match(bad.stderr, /usage: rightkit-qa-chrome/);
});
