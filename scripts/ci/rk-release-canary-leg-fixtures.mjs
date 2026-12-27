// What the rk-release-canary-leg*.test.mjs files share. The tests are in three files so that they run side by side.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import zlib from "node:zlib";
import { runLeg as runLegOn } from "./rk-release-canary-leg.mjs";

// The tests never write into the workspace scratch volume (/Volumes/D, D:): the throwaway index of contentStatus goes to the OS temp dir.
// RIGHTKIT_SCRATCH_ROOT still wins when set.
if (!process.env.RIGHTKIT_SCRATCH_ROOT) process.env.RIGHTKIT_SCRATCH_ROOT = os.tmpdir();
export const tmp = (t, prefix = "rk-leg-") => { const d = fs.mkdtempSync(path.join(os.tmpdir(), prefix)); t.after(() => fs.rmSync(d, { recursive: true, force: true })); return d; };
export const sha256 = (b) => crypto.createHash("sha256").update(b).digest("hex");
export const git = (cwd, ...args) => { const r = spawnSync("git", args, { cwd, encoding: "utf8" }); assert.equal(r.status, 0, `git ${args.join(" ")}: ${r.stderr}`); return r.stdout.trim(); };
/** A minimal ustar .tgz, `package/` prefixed like npm pack. */
export function tgz(files, { prefix = "package/" } = {}) {
  const blocks = [];
  for (const [name, content] of Object.entries(files)) {
    const data = Buffer.from(content);
    const h = Buffer.alloc(512);
    h.write(`${prefix}${name}`, 0, 100, "utf8");
    h.write("0000755\0", 100); h.write("0000000\0", 108); h.write("0000000\0", 116);
    h.write(`${data.length.toString(8).padStart(11, "0")}\0`, 124);
    h.write("00000000000\0", 136);
    h.write("        ", 148);
    h.write("0", 156); h.write("ustar\0", 257); h.write("00", 263);
    let sum = 0; for (const b of h) sum += b;
    h.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148);
    blocks.push(h, data, Buffer.alloc((512 - (data.length % 512)) % 512));
  }
  blocks.push(Buffer.alloc(1024));
  return zlib.gzipSync(Buffer.concat(blocks));
}
// ---------- parseDoctor ----------
export const PASS = "right-release 0.6.3\nconfig: /x/right-release.config.mjs\napp: x\nplatform: mac\nrightkit-registry: ok\npreflight:\n  [ok  ] compiler-cache: broker-managed; compiler-cache selection and status are recorded in build receipts\n  [WARN] ownership: pending approval\n";
// ---------- exports ----------
export function liveRepo(t, files = { "right-release.config.mjs": "export default {}\n", "mode.txt": "pass\n" }) {
  const dir = tmp(t, "rk-live-");
  const repo = path.join(dir, "app");
  fs.mkdirSync(repo);
  git(repo, "init", "-q", "-b", "trunk");
  git(repo, "config", "user.email", "t@example.com"); git(repo, "config", "user.name", "t");
  // Hermetic line endings: a global core.autocrlf=true (the Windows runners) would store the CRLF fixtures as LF.
  git(repo, "config", "core.autocrlf", "false");
  for (const [f, c] of Object.entries(files)) { fs.mkdirSync(path.dirname(path.join(repo, f)), { recursive: true }); fs.writeFileSync(path.join(repo, f), c); }
  git(repo, "add", "-A"); git(repo, "commit", "-qm", "one");
  git(repo, "remote", "add", "origin", "/somewhere/local/mirror.git");
  return { dir, repo, sha: git(repo, "rev-parse", "HEAD") };
}
// ---------- the doctor, end to end with a fake package ----------
export const cli = (body) => `import fs from "node:fs";\nconst args = process.argv.slice(2);\nconst mode = fs.readFileSync("mode.txt", "utf8").trim();\nconsole.log("right-release 9.9.9\\nargs: " + args.join(" ") + "\\nplatform: " + args[args.indexOf("--platform") + 1] + "\\npreflight:");\n${body}\n`;
export const PASS_BODY = `console.log("  [ok  ] compiler-cache: broker-managed; recorded");\nif (mode === "write") fs.writeFileSync("stray.txt", "x");\nif (mode === "fail") { console.log("  [FAIL] ownership: copy"); console.error("right-release: preflight found 1 blocking problem(s)"); process.exit(1); }\nif (mode === "fatal") { console.error("right-release: app boom at " + process.cwd()); process.exit(1); }\nif (mode === "crash") { throw new Error("kaput"); }\nif (mode === "hang") setInterval(() => {}, 1000);`;
/** A fake rightkit-gate: `--help` lists `--route`; `--route` prints the answer in ./route.json (cwd, keyed by stage or "all") or a plain
 * checkout route; ./route-mode.txt makes it crash, print junk or hang; every argv is appended to the file FAKE_GATE_LOG names. */
export const FAKE_GATE = `import fs from "node:fs";
const args = process.argv.slice(2);
if (process.env.FAKE_GATE_LOG) fs.appendFileSync(process.env.FAKE_GATE_LOG, args.join(" ") + "\\n");
if (args.includes("--help")) { console.log("usage: rightkit-gate --to check|compile|package|qualify|dev|test --route [--platform p]"); process.exit(0); }
if (!args.includes("--route")) { console.log("BUILD RAN"); process.exit(0); }
const mode = fs.existsSync("route-mode.txt") ? fs.readFileSync("route-mode.txt", "utf8").trim() : "";
if (mode === "crash") { console.error("boom"); process.exit(139); }
if (mode === "junk") { console.log("not json"); process.exit(0); }
if (mode === "hang") setInterval(() => {}, 1000);
else {
  const to = args[args.indexOf("--to") + 1];
  const base = { schema: "rightkit-gate.route/1", gate: "9.9.10", to, platform: args[args.indexOf("--platform") + 1], host: process.platform, app: ".", commit: "a".repeat(40), executor: "broker", carrier: null, route: "checkout", stages: [to], refusal: null, checkoutClean: true };
  const over = fs.existsSync("route.json") ? JSON.parse(fs.readFileSync("route.json", "utf8")) : {};
  console.log(JSON.stringify({ ...base, ...(over[to] ?? over.all ?? {}) }));
}
`;
export function sidePkg(dir, name, { body = PASS_BODY, gates = false, version = "9.9.9", extra = {} } = {}) {
  const file = path.join(dir, `${name}.tgz`);
  fs.writeFileSync(file, tgz({ "package.json": JSON.stringify({ name: "@rightkit/release", version }), "cli/right-release.mjs": cli(body), "release.mjs": gates ? 'else if (arg === "--gates") opts.gates = true;' : "", ...extra }));
  return { file, sha256: sha256(fs.readFileSync(file)), version };
}
/** The leg only runs on the hosts that own a canary platform (HOST_FOR_PLATFORM: darwin for mac/ios, win32 for win; linux owns none).
 * On any other machine the fixture plays the darwin host, so the leg's own cell loop still runs on this box. */
export const LEG_HOST = process.platform === "win32" ? "win32" : "darwin";
export const runLeg = (manifest, options = {}) => runLegOn(manifest, { host: LEG_HOST, ...options });
/** `files` are added to every app's repository (in one commit with the cell files); `attributes`, when given, is committed
 * alone afterwards, so a committed CRLF blob stays CRLF in the index while its path gets a text attribute. */
export function manifestFor(t, modes, { candidateBody, baselineBody, hang, files = {}, attributes = null, candidateFiles = {} } = {}) {
  const dir = tmp(t, "rk-leg-run-");
  const live = path.join(dir, "ws");
  fs.mkdirSync(live);
  const repos = {};
  const host = LEG_HOST;
  const platform = host === "win32" ? "win" : "mac";
  const apps = [];
  for (const [id, mode] of Object.entries(modes)) {
    const repoDir = `repo-${id}`;
    const r = liveRepo(t, { "sub/right-release.config.mjs": "export default {}\n", "sub/mode.txt": `${mode}\n`, ...files });
    if (attributes !== null) {
      fs.writeFileSync(path.join(r.repo, ".gitattributes"), attributes);
      git(r.repo, "add", ".gitattributes"); git(r.repo, "commit", "-qm", "attributes");
    }
    fs.renameSync(r.repo, path.join(live, repoDir));
    repos[repoDir] = { origin: `https://example.com/${id}.git`, sha: git(path.join(live, repoDir), "rev-parse", "HEAD") };
    apps.push({ id, repoDir, configPath: "sub/right-release.config.mjs", platforms: [platform], blocking: true });
  }
  const bundle = path.join(dir, "bundle"); fs.mkdirSync(bundle);
  const candidate = sidePkg(bundle, "candidate", { body: candidateBody ?? PASS_BODY, gates: true, version: "9.9.10", extra: { "bin/rightkit-gate.mjs": FAKE_GATE, ...candidateFiles } });
  const baseline = sidePkg(bundle, "baseline", { body: baselineBody ?? PASS_BODY, version: "9.9.9" });
  const dep = path.join(bundle, "smol-toml.tgz"); fs.writeFileSync(dep, tgz({ "package.json": "{}" }));
  const manifest = {
    sha: "c".repeat(40), version: "9.9.10", limits: { totalMinutes: 5, cellMinutes: hang ? 0.01 : 1 },
    hosts: { [host]: { workspaceRoot: live, scratchRoot: path.join(dir, "scratch"), parallel: 2 } }, apps, repos,
    artifacts: { candidate: { ...candidate, file: "candidate.tgz" }, baseline: { ...baseline, file: "baseline.tgz" }, dependency: { file: "smol-toml.tgz", sha256: sha256(fs.readFileSync(dep)) } },
  };
  return { manifest, bundle, platform, dir };
}
export const cellOf = (receipt, id, side) => receipt.cells.find((c) => c.id === id && c.side === side);
export const CRLF_DOC = { "sub/doc.md": "a\r\nb\r\n" };
