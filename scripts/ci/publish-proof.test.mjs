import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import test, { after } from "node:test";
import { fileURLToPath } from "node:url";
import { checkJobLines, checkJobName, checkResults, main, normalisedCheckJob, outsideImports, parseCheckJobName, proveCrate, proveCrates, TESTED_ENTRIES, TESTED_INPUT_DIRS, TESTED_INPUTS, untrackedImports, WORKFLOW } from "./publish-proof.mjs";

const made = [];
after(() => { for (const dir of made) fs.rmSync(dir, { recursive: true, force: true }); });

const REPO = "o/r";
const TOKEN = "test-token";

function git(cwd, args) {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", maxBuffer: 64 * 1024 * 1024 });
  if (result.status !== 0) throw new Error(`git ${args.join(" ")}: ${result.stderr}`);
  return result.stdout.trim();
}

/** Writes files into the repository and commits them; returns the new commit. */
function commit(dir, files, message = "change") {
  for (const [file, text] of Object.entries(files)) {
    fs.mkdirSync(path.dirname(path.join(dir, file)), { recursive: true });
    fs.writeFileSync(path.join(dir, file), text);
  }
  git(dir, ["add", "-A"]);
  git(dir, ["-c", "user.name=test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "commit", "-q", "-m", message]);
  return git(dir, ["rev-parse", "HEAD"]);
}

/** A new repository in the temp folder with one commit of `files`. */
function repo(files) {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "publish-proof-"));
  made.push(dir);
  git(dir, ["init", "-q", "-b", "main"]);
  return { dir, sha: commit(dir, files, "base") };
}

const LOCK = `version = 4

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "${"a".repeat(64)}"

[[package]]
name = "x"
version = "0.2.0"
dependencies = [
 "serde",
]
`;

const base = {
  "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n',
  "Cargo.lock": LOCK,
  "rust-toolchain.toml": '[toolchain]\nchannel = "1.98.0"\n',
  ".gate.toml": "# gate\n",
  "package.json": "{}\n",
  "pnpm-lock.yaml": "lockfileVersion: '9.0'\n",
  "ci/gate.config.json": "{}\n",
  "ci/known-red.json": "{}\n",
  "scripts/ci/check.mjs": "export {};\n",
  [WORKFLOW]: "name: publish crate owner\n",
};

/** A dependency line on a workspace crate by path, with its version requirement. */
const dep = (name, req = "0.2.0") => `${name} = { version = "${req}", path = "../${name}" }\n`;

function crateFiles(name, { version = "0.2.0", deps = "", extra = "" } = {}) {
  return {
    [`crates/${name}/Cargo.toml`]: `[package]\nname = "${name}"\nversion = "${version}"\nedition = "2021"\n\n[dependencies]\n${deps}${extra}`,
    [`crates/${name}/src/lib.rs`]: "pub fn value() -> u32 { 1 }\n",
  };
}

const X_DEPS = `serde = "1.0.0"\n`;
const WINDOWS_TABLE = "\n[target.'cfg(windows)'.dependencies]\nwinapi = \"0.3\"\n";
const MAC_TABLE = "\n[target.'cfg(target_os = \"macos\")'.dependencies]\nlibc = \"0.2\"\n";
/** A run of the check workflow: head_sha is the branch it was started from, the title names the commit it tested. */
function run(head, { title = head, crates = "x", ...overrides } = {}) {
  return { id: 1, head_sha: head, path: WORKFLOW, repository: { full_name: REPO }, display_title: `publish-crate-owner check @ ${title}: ${crates}`, ...overrides };
}
const job = (name, conclusion = "success") => ({ name, conclusion, status: "completed" });

/** A small GitHub API on localhost: runs and jobs by run id; every page of jobs holds 100 jobs. */
async function github(runs, jobs, fn) {
  const server = http.createServer((request, response) => {
    if (request.headers.authorization !== `Bearer ${TOKEN}`) { response.writeHead(401).end("{}"); return; }
    const url = new URL(request.url, "http://localhost");
    const match = new RegExp(`^/repos/${REPO}/actions/runs/(\\d+)(/jobs)?$`).exec(url.pathname);
    if (!match || !runs[match[1]]) { response.writeHead(404).end("{}"); return; }
    if (!match[2]) {
      if (runs[match[1]].status) { response.writeHead(runs[match[1]].status).end("{}"); return; }
      response.end(JSON.stringify(runs[match[1]]));
      return;
    }
    const attempts = jobs[match[1]] ?? [];
    const all = Array.isArray(attempts) ? attempts : url.searchParams.get("filter") === "all" ? attempts.all : attempts.latest;
    const page = Number(url.searchParams.get("page") ?? "1");
    const slice = all.slice((page - 1) * 100, page * 100);
    // A page past the last one is never asked for: the server refuses it.
    if (page > 1 && slice.length === 0) { response.writeHead(404).end("{}"); return; }
    response.end(JSON.stringify({ total_count: all.length, jobs: slice }));
  });
  await new Promise((resolve) => server.listen(0, "127.0.0.1", resolve));
  try { return await fn(`http://127.0.0.1:${server.address().port}`); } finally { server.close(); }
}

async function attempt({ root, commit: publishing, crate = "x", runIds = ["1"], runs, jobs, token = TOKEN }) {
  return github(runs, jobs, (api) => proveCrate({ root, commit: publishing, crate, runIds, repo: REPO, api, token }));
}

test("a check job name is named for its crate and system, and the inverse reads it back", () => {
  assert.equal(checkJobName("x", "linux"), "check (x)");
  assert.equal(checkJobName("x", "macos"), "check (x, macos)");
  assert.equal(checkJobName("x", "windows"), "check (x, windows)");
  for (const system of ["linux", "macos", "windows"]) assert.deepEqual(parseCheckJobName(checkJobName("rightkit-a_b", system)), { crate: "rightkit-a_b", system });
  assert.equal(parseCheckJobName("check (x, linux)"), null);
  assert.equal(parseCheckJobName("build (x)"), null);
  assert.throws(() => checkJobName("x", "freebsd"), /freebsd/);
});

test("a pass on every system from the same commit is accepted, a pass for each system may come from another named run", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("w", { extra: WINDOWS_TABLE + MAC_TABLE }) });
  const runs = { 1: run(sha, { crates: "w" }), 2: run(sha, { crates: "w" }) };
  const jobs = { 1: [job("check (w)"), job("check (w, macos)")], 2: [job("check (w, windows)")] };
  assert.deepEqual(await attempt({ root: dir, commit: sha, crate: "w", runIds: ["1", "2"], runs, jobs }), { commit: sha, proofs: { linux: "1", macos: "1", windows: "2" } });
});

test("the proof of several crates reads each named run and its job pages once, and gives each crate its run ids", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x"), ...crateFiles("y") });
  const runs = { 1: run(sha, { crates: "x y" }) };
  const jobs = { 1: ["x", "y"].flatMap((c) => [job(`check (${c})`), job(`check (${c}, macos)`), job(`check (${c}, windows)`)]) };
  await github(runs, jobs, async (api) => {
    const reads = [];
    const counting = (url, options) => { const { pathname, search } = new URL(url); reads.push(pathname + search); return fetch(url, options); };
    const result = await proveCrates({ root: dir, commit: sha, crates: ["x", "y"], runIds: ["1"], repo: REPO, api, token: TOKEN, fetchImpl: counting });
    assert.equal(reads.filter((read) => read === `/repos/${REPO}/actions/runs/1`).length, 1, "the run record is read once");
    assert.equal(reads.filter((read) => read.startsWith(`/repos/${REPO}/actions/runs/1/jobs`)).length, 1, "the job page is read once");
    assert.deepEqual(result.runs, { x: "1", y: "1" });
    assert.deepEqual(result.crates.x, result.crates.y);
  });
});

test("a crate with no proof makes the whole proof refused, names every crate that lacks it, and nothing is proved", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x"), ...crateFiles("z") });
  const runs = { 1: run(sha, { crates: "x z" }) };
  const jobs = { 1: ["x"].flatMap((c) => [job(`check (${c})`), job(`check (${c}, macos)`), job(`check (${c}, windows)`)]) };
  await github(runs, jobs, (api) => assert.rejects(
    proveCrates({ root: dir, commit: sha, crates: ["x", "z"], runIds: ["1"], repo: REPO, api, token: TOKEN }),
    (error) => /no proof for 1 of 2 crates \(z\); nothing is published/.test(error.message),
  ));
});

test("a crate with no passed Windows job is refused, and the refusal names windows", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("w", { extra: WINDOWS_TABLE }) });
  await assert.rejects(attempt({ root: dir, commit: sha, crate: "w", runs: { 1: run(sha, { crates: "w" }) }, jobs: { 1: [job("check (w)"), job("check (w, macos)")] } }), (error) => /windows/.test(error.message) && !/macos/.test(error.message));
});

test("a red Windows job is refused, and the refusal names windows", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("w", { extra: WINDOWS_TABLE }) });
  const jobs = { 1: [job("check (w)"), job("check (w, macos)"), job("check (w, windows)", "failure")] };
  await assert.rejects(attempt({ root: dir, commit: sha, crate: "w", runs: { 1: run(sha, { crates: "w" }) }, jobs }), (error) => /windows/.test(error.message) && !/macos/.test(error.message));
});

test("a pass from a commit with another Cargo.lock entry of this crate is refused, and the refusal names Cargo.lock", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const second = commit(dir, { "Cargo.lock": LOCK.replace(`checksum = "${"a".repeat(64)}"`, `checksum = "${"b".repeat(64)}"`) });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => /Cargo\.lock/.test(error.message));
});

test("a pass from a commit with another steering file is refused, and the refusal names that file", async () => {
  const steering = [...TESTED_INPUTS, "ci/zig.json", "scripts/ci/check.mjs", WORKFLOW];
  for (const file of steering) {
    const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
    const content = file.endsWith(".json") ? '{"changed": true}\n' : `${base[file] ?? ""}# changed\n`;
    const second = commit(dir, { [file]: content });
    await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes(file), file);
  }
});

test("a pass from a commit that differs only in other crates and files is accepted", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), ...crateFiles("other"), "ci/known-red.json": "{}\n" });
  const second = commit(dir, {
    "crates/other/src/lib.rs": "pub fn value() -> u32 { 2 }\n",
    "README.md": "# changed\n",
    "ci/known-red.json": JSON.stringify({ macos: { "rust:other": "red" } }) + "\n",
  });
  assert.deepEqual(await attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), { commit: second, proofs: { linux: "1" } });
});

test("a change deep in the chain refuses the pass of the package above it, when Cargo.lock is unchanged", async () => {
  const { dir, sha: first } = repo({
    ...base,
    ...crateFiles("x", { deps: X_DEPS + dep("a") }),
    ...crateFiles("a", { deps: dep("b") }),
    ...crateFiles("b", { deps: dep("c") }),
    ...crateFiles("c"),
  });
  const second = commit(dir, { "crates/c/src/lib.rs": "pub fn value() -> u32 { 3 }\n" });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes("crates/c/src/lib.rs"));
});

test("a green run whose job for this crate is red or missing is refused, and the refusal names linux", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (y)"), job("check (x)", "failure")] } }), (error) => /linux/.test(error.message));
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (y)")] } }), (error) => /linux/.test(error.message));
});

test("a run of another repository is refused, and the repository is named", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha, { repository: { full_name: "other/repo" } }) }, jobs: { 1: [job("check (x)")] } }), (error) => /other\/repo/.test(error.message));
});

test("a run of another workflow is refused, and the workflow is named", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha, { path: ".github/workflows/ci.yml" }) }, jobs: { 1: [job("check (x)")] } }), (error) => /ci\.yml/.test(error.message));
});

test("a run whose publish job would publish is refused, and the publish job is named", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (x)"), job("publish", "success")] } }), (error) => /publish/.test(error.message) && /success/.test(error.message));
});

// The job list of run 51835511543 of the repository (read-only, 2026-12-26): plan and a skipped publish are part of a real check.
const REAL_JOBS = [
  ["plan", "success"], ["check (rightkit-sidecar)", "success"], ["check (rightkit-stremio)", "success"],
  ["check (rightkit-media-services)", "failure"], ["check (rightkit-media-library)", "success"], ["check (rightkit-mpv)", "success"],
  ["check (rightkit-stream-server)", "success"], ["check (rightkit-content-views)", "success"], ["check (rightkit-child-process)", "failure"],
  ["publish", "skipped"],
];
const REAL_CRATES = "rightkit-child-process rightkit-sidecar rightkit-content-views rightkit-media-services rightkit-media-library rightkit-mpv rightkit-stremio rightkit-stream-server";

test("a real check run with plan passed and publish skipped counts as a check, and its crate passes", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("rightkit-sidecar") });
  const jobs = { 1: REAL_JOBS.map(([name, conclusion]) => job(name, conclusion)) };
  assert.deepEqual(await attempt({ root: dir, commit: sha, crate: "rightkit-sidecar", runs: { 1: run(sha, { crates: REAL_CRATES }) }, jobs }), { commit: sha, proofs: { linux: "1" } });
});

test("a run whose title is not the check form is refused, and the title is named", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const title = `publish-crate-owner x @ ${sha}`;
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha, { display_title: title }) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes(title));
});

test("a run whose check jobs name no job of this crate is refused, and the crates its jobs name are listed", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (y)")] } }), (error) => /does not check x/.test(error.message) && /\by\b/.test(error.message));
});

test("a title commit that this checkout does not have is refused, and the commit is named", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha, { title: "f".repeat(40) }) }, jobs: { 1: [job("check (x)")] } }), (error) => /not a commit of this checkout/.test(error.message));
});

test("the code is compared with the title's commit: a title commit with another lock entry is refused, even when the branch is the wanted commit", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const second = commit(dir, { "Cargo.lock": LOCK.replace(`checksum = "${"a".repeat(64)}"`, `checksum = "${"b".repeat(64)}"`) });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(second, { title: first }) }, jobs: { 1: [job("check (x)")] } }), (error) => /Cargo\.lock/.test(error.message));
});

test("the check files are compared with the branch the run started from: a branch with another script is refused, and the script is named", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const second = commit(dir, { "scripts/ci/check.mjs": "export const changed = true;\n" });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first, { title: second }) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes("scripts/ci/check.mjs"));
});

test("a red first attempt and a green second attempt of a job count as green", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const attempts = { all: [job("check (x)", "failure"), job("check (x)", "success")], latest: [job("check (x)", "success")] };
  assert.deepEqual(await attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: attempts } }), { commit: sha, proofs: { linux: "1" } });
});

test("the job of this crate is found on a later page of jobs", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const filler = Array.from({ length: 100 }, (_, i) => job(`check (filler${i})`));
  assert.deepEqual(await attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [...filler, job("check (x)")] } }), { commit: sha, proofs: { linux: "1" } });
});

test("a run that ran on a commit this checkout does not have is refused, and the commit is named", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run("f".repeat(40)) }, jobs: { 1: [job("check (x)")] } }), (error) => /not a commit of this checkout/.test(error.message));
});

test("without a token nothing is read, and the refusal names the variable", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (x)")] }, token: "" }), (error) => /GITHUB_TOKEN/.test(error.message));
});

test("a publication names several runs: a run that does not check this crate is a reason, and the next run that checks it green is the proof", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  assert.deepEqual(
    await attempt({ root: dir, commit: sha, runIds: ["1", "2"], runs: { 1: run(sha), 2: run(sha) }, jobs: { 1: [job("check (y)")], 2: [job("check (x)")] } }),
    { commit: sha, proofs: { linux: "2" } },
  );
});

test("the command prints the proof as JSON and exits 0; a refusal exits 1 naming the reason; no arguments exit 2", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  let out = "";
  let err = "";
  await github({ 1: run(sha), 2: run(sha) }, { 1: [job("check (x)")], 2: [job("check (y)")] }, async (api) => {
    const io = { root: dir, env: { GITHUB_TOKEN: TOKEN, GITHUB_REPOSITORY: REPO, GITHUB_API_URL: api }, out: (text) => { out += text; }, err: (text) => { err += text; } };
    assert.equal(await main([sha, "x", "1"], io), 0);
    assert.deepEqual(JSON.parse(out), { commit: sha, proofs: { linux: "1" } });
    out = "";
    assert.equal(await main([sha, "x", "2"], io), 1);
    assert.match(err, /linux/);
    assert.equal(out, "");
    assert.equal(await main([], io), 2);
  });
});

test("GitHub answers 401, 404 or 500, and the refusal names the route and the status", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const cases = [
    { token: "wrong", runIds: ["1"], runs: { 1: run(sha) }, status: 401, route: "/repos/o/r/actions/runs/1" },
    { token: TOKEN, runIds: ["2"], runs: { 1: run(sha) }, status: 404, route: "/repos/o/r/actions/runs/2" },
    { token: TOKEN, runIds: ["1"], runs: { 1: { status: 500 } }, status: 500, route: "/repos/o/r/actions/runs/1" },
  ];
  for (const { token, runIds, runs, status, route } of cases) {
    await assert.rejects(attempt({ root: dir, commit: sha, runIds, runs, jobs: { 1: [job("check (x)")] }, token }), (error) => error.message.includes(`HTTP ${status}`) && error.message.includes(route), String(status));
  }
});

test("no page of jobs past the last one is asked for: exactly 100 jobs are read from one page", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const jobs = [job("check (x)"), ...Array.from({ length: 99 }, (_, i) => job(`check (filler${i})`))];
  assert.deepEqual(await attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: jobs } }), { commit: sha, proofs: { linux: "1" } });
});

test("a git diff that cannot read a tree is refused, and the refusal names the diff", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "scripts/ci/check.mjs": "a\n" });
  const second = commit(dir, { "scripts/ci/check.mjs": "b\n" });
  const tree = git(dir, ["rev-parse", `${second}:scripts/ci`]);
  fs.rmSync(path.join(dir, ".git", "objects", tree.slice(0, 2), tree.slice(2)));
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(second, { title: first }) }, jobs: { 1: [job("check (x)")] } }), (error) => /git diff/.test(error.message));
});

test("a commit without Cargo.lock is refused, and the refusal names the lock entries", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  git(dir, ["rm", "-q", "Cargo.lock"]);
  const second = commit(dir, {}, "remove the lock");
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => /Cargo\.lock: entries/.test(error.message));
});

test("a Cargo.lock block without a version is not an entry, so its change is not a change of a crate's entry", async () => {
  const junk = (extra) => `\n[[package]]\nname = "x"\n${extra}`;
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "Cargo.lock": LOCK + junk("") });
  const second = commit(dir, { "Cargo.lock": LOCK + junk('checksum = "c"\n') });
  assert.deepEqual(await attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), { commit: second, proofs: { linux: "1" } });
});

test("ci/known-red.json missing in one of the commits is refused, and the refusal names the entry", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  git(dir, ["rm", "-q", "ci/known-red.json"]);
  const second = commit(dir, {}, "remove the known failures");
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => /ci\/known-red\.json: the entry of x differs/.test(error.message));
});

test("the entry of this crate in ci/known-red.json changed between the commits is refused, and the refusal names the entry", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const second = commit(dir, { "ci/known-red.json": JSON.stringify({ macos: { "rust:x": "red" } }) + "\n" });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => /ci\/known-red\.json: the entry of x differs/.test(error.message));
});

test("a crate name of the wrong form is refused, and the refusal names it", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, crate: "../x", runs: { 1: run(sha) }, jobs: { 1: [job("check (x)")] } }), (error) => /not a crate name/.test(error.message) && error.message.includes("../x"));
});

test("a run id of the wrong form, or no run id, is refused, and the refusal says the ids must be numbers", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  for (const runIds of [["abc"], []]) {
    await assert.rejects(attempt({ root: dir, commit: sha, runIds, runs: { 1: run(sha) }, jobs: { 1: [job("check (x)")] } }), (error) => /run ids must be numbers/.test(error.message));
  }
});

test("GITHUB_REPOSITORY missing is refused, and the refusal names the variable", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(proveCrate({ root: dir, commit: sha, crate: "x", runIds: ["1"], repo: "", api: "http://127.0.0.1:9", token: TOKEN }), (error) => /GITHUB_REPOSITORY/.test(error.message));
});

test("the first passing run of a system is its proof, a later passing run does not replace it", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const runs = { 1: run(sha), 2: run(sha) };
  const jobs = { 1: [job("check (x)")], 2: [job("check (x)")] };
  assert.deepEqual(await attempt({ root: dir, commit: sha, runIds: ["1", "2"], runs, jobs }), { commit: sha, proofs: { linux: "1" } });
});

test("the job name refuses a crate name of the wrong form", () => {
  assert.throws(() => checkJobName("../x", "linux"), /not a crate name/);
});

test("a Cargo.lock whose entries depend on each other in a cycle is read to its end, and a change in the cycle is named", async () => {
  const cycle = `version = 4

[[package]]
name = "x"
version = "0.2.0"
dependencies = [
 "serde",
]

[[package]]
name = "serde"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "${"a".repeat(64)}"
dependencies = [
 "x",
]
`;
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "Cargo.lock": cycle });
  const second = commit(dir, { "Cargo.lock": cycle.replace(`checksum = "${"a".repeat(64)}"`, `checksum = "${"b".repeat(64)}"`) });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => /Cargo\.lock: entries x resolves to differ: serde 1\.0\.0/.test(error.message));
});

test("a job that failed is named with its conclusion, not as not finished", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (x)", "failure")] } }), (error) => /job check \(x\) is failure/.test(error.message));
});

test("the command takes a commit, a crate and at least one run id, and exits 2 when one is missing", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const io = { root: dir, env: {}, out: () => {}, err: () => {} };
  assert.equal(await main(["", "x", "1"], io), 2);
  assert.equal(await main([sha, "", "1"], io), 2);
  assert.equal(await main([sha, "x"], io), 2);
});

const ROOT_OF_REPO = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");

test("a crate written for no system is refused, and the refusal says it has no system to prove", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "ci/gate.config.json": JSON.stringify({ rust: { x: { platforms: [] } } }) + "\n" });
  await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (x)")] } }), (error) => /no system to prove/.test(error.message));
});

test("a crate written only for macOS is proven by its macOS job, without a Linux job", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "ci/gate.config.json": JSON.stringify({ rust: { x: { platforms: ["darwin"] } } }) + "\n" });
  assert.deepEqual(await attempt({ root: dir, commit: sha, runs: { 1: run(sha) }, jobs: { 1: [job("check (x, macos)")] } }), { commit: sha, proofs: { macos: "1" } });
});

test("the files the tests read by import from outside scripts/ci are exactly the tested inputs, with the Linux-only checks as entries", async () => {
  assert.deepEqual(TESTED_ENTRIES, ["scripts/ci/linux-feature-rows.mjs", "scripts/ci/run-rows.mjs", "scripts/ci/check-pack.mjs"]);
  const outside = outsideImports(ROOT_OF_REPO, TESTED_ENTRIES);
  assert.ok(outside.includes("packages/release/feature-sets.mjs") && outside.includes("packages/release/local-publish.mjs"), "the release package the rows import is read");
  assert.deepEqual(untrackedImports(ROOT_OF_REPO, TESTED_ENTRIES, TESTED_INPUTS), [], "every outside import is an input of the tests");
  assert.deepEqual(TESTED_INPUT_DIRS, ["packages/release/"], "the release package is an input directory: its closure of imports is large");
  for (const file of ["packages/release/feature-sets.mjs", "ci/gate.config.json", "ci/asset-gated.json", ".cargo/config.toml", "clippy.toml", "rust-toolchain.toml"]) {
    assert.ok(TESTED_INPUTS.includes(file), file);
  }
});

test("an import from outside scripts/ci that the list does not name is reported, and the walk follows imports of imports", async () => {
  const { dir: root } = repo({
    "scripts/ci/entry.mjs": 'import { a } from "../../packages/a/x.mjs";\nexport const b = 1;\n',
    "packages/a/x.mjs": 'import { y } from "../../tools/y.mjs";\nimport { z } from "./z.mjs";\nexport const a = y + z;\n',
    "packages/a/z.mjs": "export const z = 1;\n",
    "tools/y.mjs": 'export const y = await import("../tools/none.mjs").catch(() => 1);\n',
  });
  assert.deepEqual(outsideImports(root, ["scripts/ci/entry.mjs"]), ["packages/a/x.mjs", "packages/a/z.mjs", "tools/none.mjs", "tools/y.mjs"]);
  assert.deepEqual(untrackedImports(root, ["scripts/ci/entry.mjs"], ["packages/a/x.mjs"]), ["packages/a/z.mjs", "tools/none.mjs", "tools/y.mjs"]);
});

test("a change to .cargo/config.toml, clippy.toml, feature-sets.mjs or a ci/*.json between the tested commit and the wanted one is refused, and the file is named", async () => {
  for (const file of [".cargo/config.toml", "clippy.toml", "packages/release/feature-sets.mjs", "ci/zig.json"]) {
    const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
    const second = commit(dir, { [file]: file.endsWith(".json") ? '{"changed": true}\n' : "# changed\n" });
    await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes(file), file);
  }
});

test("imports that form a cycle are walked once each, and the walk ends", async () => {
  const { dir: root } = repo({
    "scripts/ci/entry.mjs": 'import { x } from "../../packages/a/x.mjs";\nexport const e = x;\n',
    "packages/a/x.mjs": 'import { y } from "./y.mjs";\nexport const x = y;\n',
    "packages/a/y.mjs": 'import { x } from "./x.mjs";\nexport const y = x;\n',
  });
  assert.deepEqual(outsideImports(root, ["scripts/ci/entry.mjs"]), ["packages/a/x.mjs", "packages/a/y.mjs"]);
});

test("the crates of a run come from its job names: a title of 512 characters cut in the middle of a name still names the commit, and the crate is found", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  const many = Array.from({ length: 206 }, (_, i) => `rightkit-crate-with-a-long-name-${i}`).join(" ");
  const title = `publish-crate-owner check @ ${sha}: ${many}`.slice(0, 512);
  assert.equal(title.length, 512);
  const jobs = [job("check (x)"), ...Array.from({ length: 206 }, (_, i) => job(`check (rightkit-crate-with-a-long-name-${i})`))];
  assert.deepEqual(await attempt({ root: dir, commit: sha, runs: { 1: run(sha, { display_title: title }) }, jobs: { 1: jobs } }), { commit: sha, proofs: { linux: "1" } });
});

test("a rename out of a tested input is seen as its removal: the commit that renames clippy.toml is refused, and clippy.toml is named", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "clippy.toml": "warn = true\n" });
  fs.renameSync(path.join(dir, "clippy.toml"), path.join(dir, "docs-clippy.md"));
  const second = commit(dir, {});
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes("clippy.toml"));
});

test("a check run whose branch changed the check's workflow is refused, and the workflow is named", async () => {
  const { dir, sha: wanted } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), [WORKFLOW]: "name: a\n" });
  const branch = commit(dir, { [WORKFLOW]: "name: b\n" });
  await assert.rejects(attempt({ root: dir, commit: wanted, runs: { 1: run(branch, { title: wanted }) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes(WORKFLOW));
});

test("a changed file outside every crate and package folder counts for every crate: a fixture at the root that a test reads is refused", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "ax/skills/a.txt": "a\n" });
  const second = commit(dir, { "ax/skills/a.txt": "b\n" });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes("ax/skills/a.txt"));
});

test("a changed docs file is not a change of the code: a pass is accepted", async () => {
  const { dir, sha: first } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), "docs/guide.md": "a\n" });
  const second = commit(dir, { "docs/guide.md": "b\n" });
  assert.deepEqual(await attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), { commit: second, proofs: { linux: "1" } });
});

test("another crate's folder that this crate's sources read by a relative path is refused when it changes; one that is not read is accepted", async () => {
  const reads = { ...base, ...crateFiles("x", { deps: X_DEPS }), ...crateFiles("other"), "crates/x/src/lib.rs": 'pub const DATA: &str = include_str!("../other/data.txt");\n', "crates/other/data.txt": "one\n" };
  const { dir, sha: first } = repo(reads);
  const second = commit(dir, { "crates/other/data.txt": "two\n" });
  await assert.rejects(attempt({ root: dir, commit: second, runs: { 1: run(first) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes("crates/other/data.txt"));

  const quiet = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }), ...crateFiles("other"), "crates/other/data.txt": "one\n" });
  const next = commit(quiet.dir, { "crates/other/data.txt": "two\n" });
  assert.deepEqual(await attempt({ root: quiet.dir, commit: next, runs: { 1: run(quiet.sha) }, jobs: { 1: [job("check (x)")] } }), { commit: next, proofs: { linux: "1" } });
});

test("a title in any other form is refused: the old form, a publish, or a run for only some crates", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x", { deps: X_DEPS }) });
  for (const title of [`publish-crate-owner x @ ${sha} (check only)`, `publish-crate-owner check @ ${sha} only: x`, `publish @ ${sha}: x`]) {
    await assert.rejects(attempt({ root: dir, commit: sha, runs: { 1: run(sha, { display_title: title }) }, jobs: { 1: [job("check (x)")] } }), (error) => error.message.includes(title), title);
  }
});

// A check workflow with a top-level env, a plan, a publish and a check job. The check job reads the scripts of CLOSURE_SCRIPTS:
// run-rows.mjs names them by import, by a literal join and by a path in a string; the publish and plan jobs name other scripts.
const CHECK_WORKFLOW = [
  "name: publish crate owner",
  "env:",
  "  RUST_LOG: warn",
  "concurrency:",
  "  group: publish-crates",
  "jobs:",
  "  plan:",
  "    runs-on: ubuntu-24.04",
  "    steps:",
  "      - run: node scripts/ci/plan.mjs",
  "  publish:",
  "    needs: plan",
  "    steps:",
  "      - run: node scripts/ci/owner-upload.mjs out crate",
  "  check:",
  "    needs: plan",
  "    steps:",
  "      - run: node scripts/ci/run-rows.mjs \"$CRATE\" \"$SYSTEM\"",
  "      - run: node scripts/ci/check-pack.mjs \"$CRATE\" \"$SYSTEM\"",
  "      - run: node --input-type=module -e 'import { needsChrome } from \"./scripts/ci/provision-chrome.mjs\"'",
  "",
].join("\n");

const CLOSURE_SCRIPTS = {
  "scripts/ci/run-rows.mjs": 'import { rowsFor } from "./linux-feature-rows.mjs";\nimport { testCount } from "./test-count.mjs";\nexport const rows = rowsFor(testCount);\nexport const counted = [process.execPath, path.join(ROOT, "scripts", "ci", "test-count.mjs")];\n',
  "scripts/ci/run-rows.test.mjs": 'import { rows } from "./run-rows.mjs";\n',
  "scripts/ci/linux-feature-rows.mjs": "export function rowsFor(n) { return [n]; }\n",
  "scripts/ci/test-count.mjs": "export const testCount = 1;\n",
  "scripts/ci/check-pack.mjs": "export {};\n",
  "scripts/ci/provision-chrome.mjs": "export const needsChrome = () => false;\n",
  "scripts/ci/owner-upload.mjs": "export {};\n",
  "scripts/ci/publish-batch.mjs": "export {};\n",
  "scripts/ci/start-checks.mjs": "export {};\n",
  "scripts/ci/plan.mjs": "export {};\n",
};
const closureFiles = (extra = {}) => ({ ...base, ...crateFiles("x", { deps: X_DEPS }), ...CLOSURE_SCRIPTS, [WORKFLOW]: CHECK_WORKFLOW, ...extra });

/** A branch that started from the base commit, and a run that tested the commit made by `changes`: the check's verdict on it. */
async function verdictAfter(changes, files = closureFiles()) {
  const { dir, sha: first } = repo(files);
  const second = commit(dir, changes);
  return attempt({ root: dir, commit: second, runs: { 1: run(first, { title: second }) }, jobs: { 1: [job("check (x)")] } });
}

test("a change in a script the check job does not read keeps the proof: the publishing scripts, the plan and a test of the closure", async () => {
  for (const file of ["scripts/ci/owner-upload.mjs", "scripts/ci/publish-batch.mjs", "scripts/ci/start-checks.mjs", "scripts/ci/plan.mjs", "scripts/ci/run-rows.test.mjs"]) {
    assert.deepEqual((await verdictAfter({ [file]: "export const changed = 2;\n" })).proofs, { linux: "1" }, file);
  }
});

test("a change in a script the check job reads breaks the proof, and the script is named", async () => {
  for (const file of ["scripts/ci/run-rows.mjs", "scripts/ci/linux-feature-rows.mjs", "scripts/ci/test-count.mjs", "scripts/ci/check-pack.mjs", "scripts/ci/provision-chrome.mjs"]) {
    await assert.rejects(verdictAfter({ [file]: "export const changed = 2;\n" }), (error) => error.message.includes(file), file);
  }
});

test("a change in the check job breaks the proof, and the workflow is named: its steps, a newly named script, or its top-level env", async () => {
  await assert.rejects(verdictAfter({ [WORKFLOW]: CHECK_WORKFLOW.replace("    needs: plan\n    steps:\n      - run: node scripts/ci/run-rows", "    needs: plan\n    timeout-minutes: 5\n    steps:\n      - run: node scripts/ci/run-rows") }), (error) => error.message.includes(WORKFLOW));
  await assert.rejects(verdictAfter({ [WORKFLOW]: CHECK_WORKFLOW.replace("      - run: node scripts/ci/check-pack", "      - run: node scripts/ci/owner-upload.mjs x\n      - run: node scripts/ci/check-pack") }), (error) => error.message.includes(WORKFLOW));
  await assert.rejects(verdictAfter({ [WORKFLOW]: CHECK_WORKFLOW.replace("RUST_LOG: warn", "RUST_LOG: info") }), (error) => error.message.includes(WORKFLOW));
});

/** A check-batch job as the API gives it: its set-up steps, then one step per slot; an unused slot has no crate in its name. */
const batchJob = (system, crates, conclusion = "success") => ({
  name: `check-batch (1, ${system})`, conclusion, status: "completed",
  steps: [{ name: "The machine is ready", conclusion: "success" }, ...crates.map(([crate, result], i) => ({ name: `check slot ${i + 1}: ${crate}`, conclusion: result })), { name: `check slot ${crates.length + 1}:`, conclusion: "skipped" }],
});

test("a shared machine proves each crate by its own step: a red neighbour refuses only itself", async () => {
  assert.deepEqual(checkResults(batchJob("macos", [["x", "success"], ["y", "failure"]])).map((r) => [r.name, r.conclusion]), [["check (x, macos)", "success"], ["check (y, macos)", "failure"]]);
  assert.deepEqual(checkResults(job("publish (x)")), []);
  const { dir, sha } = repo({ ...base, ...crateFiles("x"), ...crateFiles("y"), ...crateFiles("z") });
  const runs = { 1: run(sha, { crates: "x y z" }) };
  const jobs = { 1: [batchJob("linux", [["x", "success"], ["y", "failure"], ["z", "skipped"]], "failure")] };
  assert.deepEqual((await attempt({ root: dir, commit: sha, runs, jobs })).proofs, { linux: "1" });
  await assert.rejects(attempt({ root: dir, commit: sha, crate: "y", runs, jobs }), /job check \(y\) is failure/);
  await assert.rejects(attempt({ root: dir, commit: sha, crate: "z", runs, jobs }), /job check \(z\) is skipped/);
});

test("a shared machine whose set-up failed, or that was cancelled, proves no crate", async () => {
  const { dir, sha } = repo({ ...base, ...crateFiles("x") });
  const runs = { 1: run(sha) };
  for (const result of ["skipped", "cancelled", null]) await assert.rejects(attempt({ root: dir, commit: sha, runs, jobs: { 1: [batchJob("linux", [["x", result]], "failure")] } }), /job check \(x\) is/, String(result));
});

test("a result is compared with the job that gave it: a change to the shared job keeps the single job's passes, and the other way round", async () => {
  const both = `${CHECK_WORKFLOW}  check-batch:\n    needs: plan\n    steps:\n      - run: bash scripts/ci/check-one.sh "$CRATE" "$SYSTEM"\n`;
  const files = closureFiles({ [WORKFLOW]: both, "scripts/ci/check-one.sh": "node scripts/ci/run-rows.mjs\nnode scripts/ci/check-pack.mjs\n" });
  const verdict = async (changes, jobs) => {
    const { dir, sha: first } = repo(files);
    const second = commit(dir, changes);
    return attempt({ root: dir, commit: second, runs: { 1: run(first, { title: second }) }, jobs: { 1: jobs } });
  };
  const single = [job("check (x)")];
  const shared = [batchJob("linux", [["x", "success"]])];
  const sharedChanged = { [WORKFLOW]: both.replace("bash scripts/ci/check-one.sh", "bash -x scripts/ci/check-one.sh") };
  const singleChanged = { [WORKFLOW]: both.replace("node scripts/ci/check-pack.mjs", "node --trace-warnings scripts/ci/check-pack.mjs") };
  const added = { [WORKFLOW]: both, "scripts/ci/check-one.sh": "exit 0\n" };
  assert.deepEqual((await verdict(sharedChanged, single)).proofs, { linux: "1" });
  assert.deepEqual((await verdict(singleChanged, shared)).proofs, { linux: "1" });
  assert.deepEqual((await verdict(added, single)).proofs, { linux: "1" }, "check-one.sh is read by the shared job alone");
  await assert.rejects(verdict(sharedChanged, shared), (error) => error.message.includes(WORKFLOW));
  await assert.rejects(verdict(singleChanged, single), (error) => error.message.includes(WORKFLOW));
  await assert.rejects(verdict(added, shared), /check-one\.sh is a script the check job reads/);
  await assert.rejects(verdict({ "scripts/ci/run-rows.mjs": "export {};\n" }, shared), /run-rows\.mjs/, "the scripts check-one.sh runs count too");
});

test("a change in the other jobs or the top-level concurrency keeps the proof; a comment in the check job does too", async () => {
  assert.deepEqual((await verdictAfter({ [WORKFLOW]: CHECK_WORKFLOW.replace("owner-upload.mjs out crate", "owner-upload.mjs out crate extra") })).proofs, { linux: "1" });
  assert.deepEqual((await verdictAfter({ [WORKFLOW]: CHECK_WORKFLOW.replace("group: publish-crates", "group: publish-crates-two") })).proofs, { linux: "1" });
  assert.deepEqual((await verdictAfter({ [WORKFLOW]: CHECK_WORKFLOW.replace("    steps:\n      - run: node scripts/ci/run-rows", "    steps:\n      # a note\n      - run: node scripts/ci/run-rows") })).proofs, { linux: "1" });
});

test("a script the check reads through another folder's import, or named in a string it reads, counts; one that nothing reads does not", async () => {
  const files = closureFiles({
    "scripts/ci/run-rows.mjs": 'import "../../packages/release/rows.mjs";\nexport const names = "scripts/ci/publish-batch.mjs";\n',
    "packages/release/rows.mjs": 'import { deep } from "../../scripts/ci/deep.mjs";\nexport const r = deep;\n',
    "scripts/ci/deep.mjs": "export const deep = 1;\n",
  });
  await assert.rejects(verdictAfter({ "scripts/ci/deep.mjs": "export const deep = 2;\n" }, files), (error) => error.message.includes("scripts/ci/deep.mjs"));
  await assert.rejects(verdictAfter({ "scripts/ci/publish-batch.mjs": "export const changed = 2;\n" }, files), (error) => error.message.includes("scripts/ci/publish-batch.mjs"));
  assert.deepEqual((await verdictAfter({ "scripts/ci/start-checks.mjs": "export const changed = 2;\n" }, files)).proofs, { linux: "1" });
});

test("a name built at run time in what the check reads makes every script count, as before; the publish job still keeps the proof", async () => {
  const dynamicImport = closureFiles({ "scripts/ci/linux-feature-rows.mjs": "export const load = (name) => import(`./${name}.mjs`);\n" });
  await assert.rejects(verdictAfter({ "scripts/ci/owner-upload.mjs": "export const changed = 2;\n" }, dynamicImport), (error) => error.message.includes("scripts/ci/owner-upload.mjs") && error.message.includes("cannot be worked out"));
  assert.deepEqual((await verdictAfter({ [WORKFLOW]: CHECK_WORKFLOW.replace("owner-upload.mjs out crate", "owner-upload.mjs out crate extra") }, dynamicImport)).proofs, { linux: "1" });

  const joined = closureFiles({ "scripts/ci/linux-feature-rows.mjs": 'export const load = (file) => import(path.join(root, "scripts", "ci", file));\n' });
  await assert.rejects(verdictAfter({ "scripts/ci/publish-batch.mjs": "export const changed = 2;\n" }, joined), (error) => error.message.includes("cannot be worked out"));

  const built = closureFiles({ [WORKFLOW]: CHECK_WORKFLOW.replace("node scripts/ci/check-pack.mjs", "node scripts/ci/check-$ROW.mjs") });
  await assert.rejects(verdictAfter({ "scripts/ci/owner-upload.mjs": "export const changed = 2;\n" }, built), (error) => error.message.includes("cannot be worked out"));
});

test("the check job is read with the top-level env, without comments; a workflow with no check job has none to read", () => {
  const lines = checkJobLines(CHECK_WORKFLOW);
  assert.deepEqual(lines.slice(0, 2), ["env:", "  RUST_LOG: warn"], "the top-level env comes first");
  assert.equal(lines[2], "  check:", "then the check job");
  assert.ok(lines.includes("      - run: node --input-type=module -e 'import { needsChrome } from \"./scripts/ci/provision-chrome.mjs\"'"), "the check's last step is read");
  assert.ok(lines.every((line) => !line.includes("concurrency") && !line.includes("publish-crates")), "the top-level concurrency and the other jobs are not read");
  assert.equal(checkJobLines("name: no check\njobs:\n  publish:\n    steps: []\n"), null);
  assert.equal(normalisedCheckJob("name: no check\n"), null);
  assert.doesNotMatch(normalisedCheckJob(CHECK_WORKFLOW.replace("      - run: node scripts/ci/check-pack", "      # note\n      - run: node scripts/ci/check-pack")), /note/);
});
