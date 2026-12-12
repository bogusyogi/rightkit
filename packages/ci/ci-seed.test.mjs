// orthic#36 item 142: the seeding route. With plain limits (the rust-hybrid ci job stops at 38 minutes) and a gate home
// that is saved only by a green run, an app whose cold build passes the limit could never save a home: every run cold,
// stopped, nothing saved. `ciSeed` in .rightgit.json records Adrian's approval of ONE longer run (OWNER-DECISIONS G16)
// and renders it into the reviewed workflow. These tests hold the conditions of the reviewer's verdict (7639718331).
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { CI_JOB_LIMIT_MINUTES, CI_OTHER_JOBS_MINUTES, CI_SEED_MAX_DAYS, ciSeedRunMinutes, validateManifest } from "./manifest.mjs";
import { renderLanes } from "./sync.mjs";

const DAY = 86400000;
const NOW = new Date("2026-12-12T15:30:00Z");
const day = (offset, from = NOW) => new Date(Date.parse(`${from.toISOString().slice(0, 10)}T00:00:00Z`) + offset * DAY).toISOString().slice(0, 10);
const BASE = {
  schemaVersion: 1,
  compile: "github-actions-only",
  lanes: ["ci", "release-candidate"],
  matrix: { os: ["macos-15", "windows-2025"], node: ["24"] },
  packageManager: "pnpm@12.29.0",
  templateVersion: "1.0.0",
  profile: "rust-hybrid",
  gate: { path: "tools/gate" },
  candidate: { os: ["macos-15"], buildScript: "b", checkScript: "c", artifactRoot: "t", admissionScript: "a", stageSummaryScript: "s" },
};
// Adrian approved a run of 95 minutes; the ci job's share of it is 73 (the reviewer's condition (a) on #2272).
const SEED = { timeoutMinutes: 73, approvedBy: "Adrian", quote: "yes, one seeding run of 95 minutes on Windows", issue: "bogusyogi/orthic#36", expires: day(3) };
const TIP = "github.ref_name == github.event.repository.default_branch && inputs.expected_sha == github.sha";
const INPUT = "github.event_name == 'workflow_dispatch' && inputs.seed_rust_cache";

const errorsOf = (manifest, now = NOW) => validateManifest(manifest, { now }).errors;
function render(manifest) {
  // The render validates against the real clock, so a fixture's last day is counted from today.
  const live = manifest.ciSeed ? { ...manifest, ciSeed: { ...manifest.ciSeed, expires: day(3, new Date()) } } : manifest;
  assert.deepEqual(validateManifest(live).errors, []);
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-seed-"));
  try {
    writeFileSync(path.join(dir, "package.json"), JSON.stringify({ name: "fixture", devDependencies: { "@rightkit/release": "0.6.52" } }));
    return Object.fromEntries(renderLanes(live, dir).map((file) => [file.lane, file.content]));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}
const ciJob = (content) => content.slice(content.indexOf("\n  ci:\n"), content.indexOf("\n  gate-home-prune:\n"));
const limitOf = (job) => /\n {4}timeout-minutes: (.+)\n/.exec(job)[1];

test("without ciSeed the ci job's limit is the plain number and nothing about seeding a longer run is rendered", () => {
  for (const manifest of [BASE, { ...BASE, ciIncremental: true }]) {
    const content = render(manifest).ci;
    assert.equal(limitOf(ciJob(content)), String(CI_JOB_LIMIT_MINUTES));
    assert.ok(!content.includes("Stop a seeding run after the approval's last day"));
    assert.ok(!content.includes("run_attempt == 1"));
  }
  assert.ok(!render(BASE).ci.includes("seed_rust_cache"), "plain mode has no seeding input without an entry");
});

test("with ciSeed the approved minutes reach one run only: a seeding dispatch, first attempt, of the default branch's own tip", () => {
  for (const manifest of [{ ...BASE, ciSeed: SEED }, { ...BASE, ciIncremental: true, ciSeed: SEED }]) {
    const content = render(manifest).ci;
    const job = ciJob(content);
    assert.equal(limitOf(job), `\${{ (${INPUT} && github.run_attempt == 1 && ${TIP}) && 73 || ${CI_JOB_LIMIT_MINUTES} }}`);
    assert.equal(CI_JOB_LIMIT_MINUTES, 38, "every other run keeps the limit job-limits.test.mjs sums to 60");
    assert.match(content, /\n {6}seed_rust_cache:\n {8}description: .*\n {8}type: boolean\n {8}default: false\n/, "the seeding input is a boolean that defaults to false");
    // The run that gets the minutes is the run that saves: the save rule carries the same tip condition.
    assert.ok(job.includes(`if: \${{ success() && ${TIP} }}`));
    // No other job's limit moves, and no other lane's.
    assert.match(content, /\n {2}check:\n[\s\S]*?\n {4}timeout-minutes: 15\n/);
    assert.match(content, /\n {2}private-repo-guard:\n {4}runs-on: ubuntu-24\.04\n {4}timeout-minutes: 2\n/);
    assert.match(content, /\n {2}gate-home-prune:\n[\s\S]*?\n {4}timeout-minutes: 5\n/);
  }
  assert.equal(render({ ...BASE, ciSeed: SEED })["release-candidate"], render(BASE)["release-candidate"], "the release-candidate lane is untouched");
});

test("the rendered minutes are the manifest's, whatever the number", () => {
  // The reviewer's condition (c) on #2272: with one fixture value, a renderer that hard-codes it passes every test.
  const seen = new Set();
  for (const timeoutMinutes of [CI_JOB_LIMIT_MINUTES + 1, 73, 95, 101, 360]) {
    const content = render({ ...BASE, ciSeed: { ...SEED, timeoutMinutes } }).ci;
    const job = ciJob(content);
    const limit = limitOf(job);
    assert.equal(limit, `\${{ (${INPUT} && github.run_attempt == 1 && ${TIP}) && ${timeoutMinutes} || ${CI_JOB_LIMIT_MINUTES} }}`);
    assert.ok(job.includes(`\n          MINUTES: "${timeoutMinutes}"\n`), "the seeding step prints the same number");
    assert.ok(job.includes(`\n          RUN_MINUTES: "${timeoutMinutes + 22}"\n`), "and the whole run's");
    assert.equal((content.match(new RegExp(`&& ${timeoutMinutes} \\|\\|`, "g")) ?? []).length, 1, "once, on the ci job");
    seen.add(limit);
  }
  assert.equal(seen.size, 5, "five entries render five limits");
});

test("the run Adrian approves is the whole chain: the ci job's limit plus the guard, check and prune jobs", () => {
  const content = render({ ...BASE, ciSeed: SEED }).ci;
  const limit = (name) => Number(new RegExp(`\\n {2}${name}:\\n[\\s\\S]*?\\n {4}timeout-minutes: (\\d+)\\n`).exec(content)[1]);
  const others = limit("private-repo-guard") + limit("check") + limit("gate-home-prune");
  assert.equal(others, CI_OTHER_JOBS_MINUTES, "the constant is the sum of the three rendered limits");
  assert.equal(CI_OTHER_JOBS_MINUTES, 22);
  assert.equal(CI_JOB_LIMIT_MINUTES + CI_OTHER_JOBS_MINUTES, 60, "a plain run fits in 60 (G16)");
  // The four jobs run one after another, so their limits add up.
  assert.match(content, /\n {2}check:\n(?: {4}.*\n)*? {4}needs: \[private-repo-guard\]\n/);
  assert.match(ciJob(content), /^\n {2}ci:\n {4}needs: \[private-repo-guard, check\]\n/);
  assert.match(content.slice(content.indexOf("\n  gate-home-prune:\n")), /^\n {2}gate-home-prune:\n {4}needs: \[ci\]\n/);
  // `supersede` runs beside `check`, after the guard, and no job waits for it: it adds nothing while it is no longer.
  assert.match(content, /\n {2}supersede:\n {4}needs: \[private-repo-guard\]\n/);
  assert.ok(limit("supersede") <= limit("check"));
  assert.ok(!/needs: \[[^\]]*supersede/.test(content));
  assert.equal(ciSeedRunMinutes(73), 95, "an approved run of 95 minutes means timeoutMinutes 73 at most");
  assert.equal(ciSeedRunMinutes(SEED.timeoutMinutes), SEED.timeoutMinutes + others);
  // The documents an app lead reads state the same sum.
  const here = (name) => readFileSync(new URL(name, import.meta.url), "utf8");
  assert.ok(here("./README.md").includes(`so the run he approves is \`timeoutMinutes\` + ${others}: an approved run of 95 minutes means \`timeoutMinutes\` ${95 - others} at most, not 95.`));
  const schema = JSON.parse(here("./manifest.schema.json")).properties.ciSeed;
  assert.ok(schema.description.includes(`which is timeoutMinutes + ${others}, so an approved run of 95 minutes means ${95 - others} here at most.`));
  assert.ok(schema.properties.timeoutMinutes.description.includes(`less ${others} (guard 2 + check 15 + prune 5)`));
  assert.ok(here("./README.md").includes("- **One first attempt per dispatch, not one run.**"));
  assert.ok(here("./README.md").includes("a second seeding dispatch, after one that failed, timed out or was cancelled, needs Adrian's words again."));
});

test("the seeding run's first step stops it, before the checkout, once the approval's last day has passed", { skip: process.platform === "win32" }, () => {
  const content = render({ ...BASE, ciSeed: SEED }).ci;
  const job = ciJob(content);
  const steps = job.slice(job.indexOf("\n    steps:\n") + "\n    steps:\n".length);
  assert.ok(steps.startsWith("      - name: Stop a seeding run after the approval's last day (G16)\n"), "it is the first step of the job");
  const block = steps.slice(0, steps.indexOf("\n      - ", 1));
  assert.ok(block.includes(`        if: \${{ ${INPUT} }}\n`), "it runs on every seeding dispatch, whatever the ref or the attempt");
  assert.ok(block.includes(`          EXPIRES: "${day(3, new Date())}"\n`), "the rendered day is the manifest's");
  const script = block.slice(block.indexOf("        run: |\n") + "        run: |\n".length).split("\n").map((line) => line.replace(/^ {10}/, "")).join("\n");
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-ci-seed-step-"));
  try {
    const bin = path.join(dir, "bin");
    mkdirSync(bin);
    // A stand-in `date` that answers the day under test, and refuses any other use.
    writeFileSync(path.join(bin, "date"), "#!/bin/sh\n[ \"$1\" = \"-u\" ] && [ \"$2\" = \"+%F\" ] || exit 9\necho \"$FAKE_TODAY\"\n");
    chmodSync(path.join(bin, "date"), 0o755);
    const run = (today, env = {}) => spawnSync("bash", ["-c", script], { encoding: "utf8", env: { PATH: `${bin}${path.delimiter}${process.env.PATH}`, FAKE_TODAY: today, EXPIRES: "2026-12-15", ATTEMPT: "1", TIP: "true", MINUTES: "73", RUN_MINUTES: "95", ...env } });
    for (const today of ["2026-12-12", "2026-12-15"]) {
      const result = run(today);
      assert.equal(result.status, 0, `${today}: ${result.stdout}${result.stderr}`);
      assert.match(result.stdout, /^Seeding run: this job's limit is 73 minutes on this attempt \(ciSeed, last day 2026-12-15\)\. With the guard, check and prune jobs the run may take 95 minutes: Adrian's approval must cover that number\.$/m);
    }
    for (const today of ["2026-12-16", "2027-01-01", "2026-12-15x"]) {
      const result = run(today);
      assert.equal(result.status, 1, `${today}: stopped`);
      assert.match(result.stdout, /^::error::RK_SEED_EXPIRED \(G16\): .* ended on 2026-12-15 and today is .* Nothing was compiled\. Remove the entry; a new seeding run needs Adrian's own words\.$/m);
    }
    for (const env of [{ ATTEMPT: "2" }, { TIP: "false" }]) {
      const result = run("2026-12-12", env);
      assert.equal(result.status, 0, "a re-run or another ref is not stopped here; its limit is the plain one");
      assert.match(result.stdout, /^::warning::RK_SEED_NOT_RAISED: .* so the limit stays 38 minutes\.$/m);
      assert.ok(!result.stdout.includes("Seeding run: this job's limit"));
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("an entry is refused unless it carries Adrian's name, his words, where they stand, the approved minutes and a last day", () => {
  const withSeed = (seed) => errorsOf({ ...BASE, ciSeed: seed });
  const one = (seed, pattern) => {
    const errors = withSeed(seed);
    assert.equal(errors.length, 1, JSON.stringify(errors));
    assert.match(errors[0], pattern);
  };
  assert.deepEqual(withSeed(SEED), []);
  for (const approvedBy of ["adrian", "Adrian ", "Orchestrator", "", undefined, null, ["Adrian"]]) one({ ...SEED, approvedBy }, /^ciSeed\.approvedBy must be "Adrian": a run over 60 minutes needs Adrian's own words \(OWNER-DECISIONS G16\)$/);
  for (const quote of ["", " ", "y", undefined, 7, "line one\nline two", "x".repeat(501)]) one({ ...SEED, quote }, /^ciSeed\.quote must be Adrian's own words approving this run, on one line .*\(OWNER-DECISIONS G16\)$/);
  for (const issue of ["", undefined, "36", "#36", "orthic#36", "bogusyogi/orthic", "bogusyogi/orthic#0", "https://github.com/bogusyogi/orthic/issues/36", "bogusyogi/orthic#36 "]) one({ ...SEED, issue }, /^ciSeed\.issue must name where Adrian's words stand, as <owner>\/<repository>#<number>; the reviewer checks the quote there before the entry lands$/);
  for (const timeoutMinutes of [CI_JOB_LIMIT_MINUTES, 1, 0, -5, 361, 90.5, "95", undefined, null]) one({ ...SEED, timeoutMinutes }, /^ciSeed\.timeoutMinutes must be a whole number above 38 \(the ci job's own limit\) and at most 360: the ci job's limit for this one run\. The run Adrian approves is the whole chain, this limit plus 22 minutes \(guard 2 \+ check 15 \+ prune 5\), so it is his number less 22 at most$/);
  assert.deepEqual(withSeed({ ...SEED, timeoutMinutes: CI_JOB_LIMIT_MINUTES + 1 }), []);
  assert.deepEqual(withSeed({ ...SEED, timeoutMinutes: 360 }), []);
  one({ ...SEED, note: "x" }, /^ciSeed has an unknown field: note$/);
  for (const seed of [true, "yes", null, [], 95]) assert.match(errorsOf({ ...BASE, ciSeed: seed })[0], /^ciSeed must be an object \{ timeoutMinutes, approvedBy, quote, issue, expires \}; a run over 60 minutes needs Adrian's own words \(OWNER-DECISIONS G16\)$/);
  assert.equal(withSeed({}).length, 5, "an empty entry is refused for each of the five");
});

test("the last day is a real date, not past, and at most 7 days ahead", () => {
  const withDay = (expires, now = NOW) => errorsOf({ ...BASE, ciSeed: { ...SEED, expires } }, now);
  assert.equal(CI_SEED_MAX_DAYS, 7);
  assert.deepEqual(withDay(day(0)), [], "today is still inside");
  assert.deepEqual(withDay(day(7)), [], "the seventh day is the last allowed");
  assert.deepEqual(withDay(day(0), new Date("2026-12-12T23:59:59Z")), [], "UTC, to the end of the day");
  assert.match(withDay(day(-1))[0], /^ciSeed expired on 2026-12-11 \(today is 2026-12-12, UTC\): remove the entry; a new seeding run needs Adrian's own words again \(OWNER-DECISIONS G16\)$/);
  assert.match(withDay("2026-12-12", new Date("2026-12-13T00:00:00Z"))[0], /^ciSeed expired on 2026-12-12 /);
  assert.match(withDay(day(8))[0], /^ciSeed\.expires 2026-12-20 is more than 7 days ahead \(today is 2026-12-12, UTC; the last day allowed is 2026-12-19\): .*\(OWNER-DECISIONS G16\)$/);
  assert.match(withDay("2027-12-12")[0], /is more than 7 days ahead/);
  for (const expires of ["", undefined, null, 20261215, "2026-2-3", "2026-12-15T00:00:00Z", "15-12-2026", "2026-02-30", "2026-13-01", "soon"]) {
    const errors = withDay(expires);
    assert.equal(errors.length, 1, JSON.stringify(errors));
    assert.match(errors[0], /^ciSeed\.expires must be a real date, YYYY-MM-DD \(UTC\): the last day the seeding run may start$/);
  }
  // The same entry that was valid is refused once its day has passed, so sync and drift force it out of the manifest.
  assert.deepEqual(errorsOf({ ...BASE, ciSeed: SEED }), []);
  assert.equal(errorsOf({ ...BASE, ciSeed: SEED }, new Date(Date.parse(`${SEED.expires}T00:00:00Z`) + DAY)).length, 1);
});

test("ciSeed belongs to the rust-hybrid profile only", () => {
  const node = { schemaVersion: 1, compile: "github-actions-only", lanes: ["ci"], matrix: { os: ["macos-15"], node: ["24"] }, packageManager: "pnpm@12.29.0", templateVersion: "1.0.0" };
  assert.deepEqual(errorsOf(node), []);
  assert.deepEqual(errorsOf({ ...node, ciSeed: SEED }), ["ciSeed is only valid for profile 'rust-hybrid'"]);
});
