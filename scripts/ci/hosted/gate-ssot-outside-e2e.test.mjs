// SSOT rows that the ledger set aside as "outside" but that name a program: L32 (retired trust refresh command)
// and L43 / L44 (distribution scans on final products and on RightKit's shared browser crate).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { root } from "../gate-regressions.mjs";

const release = path.join(root, "packages/release");
const cli = path.join(release, "cli/right-release.mjs");
const mkdtemp = (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-ssot-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  return dir;
};
const run = (cwd, file, args) => spawnSync(process.execPath, [file, ...args], {
  cwd, env: { HOME: cwd, PATH: process.env.PATH }, encoding: "utf8", timeout: 60000,
});

test("L32 the host trust refresh is retired: no administrator step is offered, only the shipped lists", (t) => {
  const cwd = mkdtemp(t);
  const refresh = run(cwd, cli, ["ownership", "trust-refresh"]);
  assert.ifError(refresh.error);
  assert.equal(refresh.status, 2, refresh.stderr);
  const text = refresh.stdout + refresh.stderr;
  assert.match(text, /trust-refresh is retired/);
  assert.match(text, /nothing needs an administrator or a refreshed host trust file/);
  assert.match(text, /ownership-repositories\.json/);
  const sync = run(cwd, cli, ["ownership", "trust-sync"]);
  assert.equal(sync.status, 0, sync.stderr);
  assert.match(sync.stdout + sync.stderr, /trust-sync is retired/);
  // Negative control: a command that is not retired does not print the retirement text.
  const other = run(cwd, cli, ["ownership", "--help"]);
  assert.equal(other.status, 0, other.stderr);
  assert.doesNotMatch(other.stdout + other.stderr, /is retired: no release|trust-refresh is retired, like/);
  assert.deepEqual(fs.readdirSync(cwd), []);
});

const SCANNER = `
import { scanForQaControl } from ${JSON.stringify(path.join(release, "qa-control-scan.mjs"))};
import { bufferSwitchFindings } from ${JSON.stringify(path.join(release, "release-switch-scan.mjs"))};
import fs from "node:fs";
const [dir] = process.argv.slice(1);
const out = {};
for (const name of fs.readdirSync(dir).sort()) {
  const file = dir + "/" + name;
  out[name] = {
    qa: scanForQaControl([file]).map((f) => f.rule),
    switches: bufferSwitchFindings(fs.readFileSync(file)).map((f) => f.reason),
  };
}
console.log(JSON.stringify(out));
`;
const ELF = Buffer.from([0x7f, 0x45, 0x4c, 0x46]);
const binary = (...strings) => Buffer.concat([ELF, Buffer.alloc(60), ...strings.map((s) => Buffer.from(`\0${s}\0`, "latin1"))]);

test("L43 L44 the release scan refuses a binary with a debugging port, devtools or a data-root switch, and passes the pipe-only browser", (t) => {
  const cwd = mkdtemp(t);
  const dir = path.join(cwd, "bins");
  fs.mkdirSync(dir);
  fs.writeFileSync(path.join(dir, "a-pipe-only.bin"), binary("--remote-debugging-pipe", "--remote-debugging-io-pipes", "remote-debugging-port"));
  fs.writeFileSync(path.join(dir, "b-port.bin"), binary("--remote-debugging-port"));
  fs.writeFileSync(path.join(dir, "c-devtools.bin"), binary("plugin:webview|internal_toggle_devtools"));
  fs.writeFileSync(path.join(dir, "d-data-root.bin"), binary("RIGHTKIT_QA_DATA_DIR"));
  const r = spawnSync(process.execPath, ["--input-type=module", "-e", SCANNER, dir], { cwd, env: { HOME: cwd, PATH: process.env.PATH }, encoding: "utf8", timeout: 60000 });
  assert.ifError(r.error);
  assert.equal(r.status, 0, r.stderr);
  const got = JSON.parse(r.stdout);
  // Good control: the pipe-only launch (what rightkit-browser 0.3.13 ships) is clean.
  assert.deepEqual(got["a-pipe-only.bin"], { qa: [], switches: [] });
  // Defect arms, each with its own rule.
  assert.deepEqual(got["b-port.bin"].qa, ["remote-debugging"]);
  assert.deepEqual(got["c-devtools.bin"].qa, ["tauri-devtools"]);
  assert.ok(got["d-data-root.bin"].switches.some((s) => s.includes("RIGHTKIT_QA_DATA_DIR")), JSON.stringify(got["d-data-root.bin"]));
});

const REGISTRATION = `
import { verifyRepositoryRegistration } from ${JSON.stringify(path.join(release, "ownership-approval.mjs"))};
const trust = { schema: 1, revokedKeyIds: [], verifiedTrackingEvidence: [], minimumScannerVersion: "1", minimumCatalogVersion: "1", repositories: [{ repositoryIdentity: "https://github.com/someone/else", roots: ["."], visibility: "private" }] };
const out = {};
for (const id of ["https://github.com/bogusyogi/pulse", "https://github.com/nobody/never-registered"]) {
  const r = verifyRepositoryRegistration(trust, id);
  out[id] = { ok: r.ok, problems: r.problems, warnings: r.warnings ?? [] };
}
console.log(JSON.stringify(out));
`;

// Supporting check only (module level): the real command reads the host's protected trust file from a fixed path
// (DEFAULT_TRUST_PATH, ownership-approval.mjs:10, Windows and macOS only), so a process cannot be pointed elsewhere.
test("L32 a repository the host's protected registry lacks but this gate ships is admitted with a warning; an unknown one is refused", (t) => {
  const cwd = mkdtemp(t);
  const r = spawnSync(process.execPath, ["--input-type=module", "-e", REGISTRATION], { cwd, env: { HOME: cwd, PATH: process.env.PATH }, encoding: "utf8", timeout: 60000 });
  assert.ifError(r.error);
  assert.equal(r.status, 0, r.stderr);
  const got = JSON.parse(r.stdout);
  const shipped = got["https://github.com/bogusyogi/pulse"];
  assert.equal(shipped.ok, true, JSON.stringify(shipped));
  assert.match(shipped.warnings.join(" "), /shipped list/);
  const unknown = got["https://github.com/nobody/never-registered"];
  assert.equal(unknown.ok, false);
  assert.match(unknown.problems.join(" "), /not registered in protected trust/);
});

// Supporting check only (source text, not a compiled binary): no source of the shared browser crate carries the
// launch argument the release scan refuses.
test("L44 the rightkit-browser crate source carries no debugging-port launch argument or WebView2 argument variable", (t) => {
  const src = path.join(root, "crates/rightkit-browser/src");
  const files = fs.readdirSync(src).filter((n) => n.endsWith(".rs"));
  assert.ok(files.includes("proc.rs"));
  const bad = ["--remote-debugging-port", "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS"];
  const hits = (text) => bad.filter((s) => text.includes(s));
  for (const name of files) assert.deepEqual(hits(fs.readFileSync(path.join(src, name), "utf8")), [], name);
  assert.ok(fs.readFileSync(path.join(src, "proc.rs"), "utf8").includes("--remote-debugging-pipe") || files.some((n) => fs.readFileSync(path.join(src, n), "utf8").includes("remote-debugging-pipe")));
  // Negative control: the recorded launch argument is found by the same check.
  assert.deepEqual(hits('Command::new(chrome).arg("--remote-debugging-port=0")'), ["--remote-debugging-port"]);
});
