// One fixture commit breaks four static rules at once (the HeardRight ship, 2026-12-19: four runs for four fast metadata checks).
// A single app check must name every finding, and `right-release doctor` must judge the commits as `package` does.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "node:child_process";
import test from "node:test";
import { RULES, commitMessageProblems, runAppCheck } from "./app-check.mjs";
import { withCargoNoticeHint } from "./rightkit-registry-resolver.mjs";
import { withoutTripwire } from "./compiler-tripwire.mjs";

const git = (cwd, ...args) => {
  const r = spawnSync("git", ["-c", "user.name=t", "-c", "user.email=t@invalid", "-c", "commit.gpgsign=false", ...args], { cwd, encoding: "utf8" });
  assert.equal(r.status, 0, r.stderr);
  return r.stdout.trim();
};
const sha = (text) => createHash("sha256").update(text).digest("hex");

function fixture(t) {
  const repo = fs.mkdtempSync(path.join(os.tmpdir(), "rk-aggregate-"));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  git(repo, "init", "-q", "-b", "main");
  fs.writeFileSync(path.join(repo, "README.md"), "base\n");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "base (#1)");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD");
  // The one commit: a code change with no issue, no Contract line, and a notice that records an old Cargo.lock digest.
  const put = (rel, text) => { fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true }); fs.writeFileSync(path.join(repo, rel), text); };
  put("sites/hr/legal-snapshot.config.json", JSON.stringify({ legalDir: "public/legal-bundle", notices: { template: "t.md", path: "THIRD_PARTY_NOTICES.md", hashes: { cargo: "legal-sources/src-tauri/Cargo.lock" } } }));
  put("sites/hr/public/legal-bundle/THIRD_PARTY_NOTICES.md", `# Notices\nGenerated from src-tauri/Cargo.lock sha256=${sha("lock v0\n")}\n`);
  put("sites/hr/legal-sources/src-tauri/Cargo.lock", "lock v1\n");
  put("src/a.mjs", "export const a = 1;\n");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "Move the pin and touch the lock");
  return repo;
}

test("one app check over a commit that breaks G28 twice and CA-14 prints all three findings, in worktree mode as doctor runs it", (t) => {
  const repo = fixture(t);
  const rules = RULES.filter((r) => r.id === "commit-citations" || r.id === "notice-lock-digest");
  assert.equal(rules.length, 2);
  const result = runAppCheck({ repo, mode: "worktree", rules });
  const text = result.lines.join("\n");
  assert.equal(result.exitCode, 1);
  assert.match(text, /commit-citations \(G28\): commit [0-9a-f]{12} \(Move the pin and touch the lock\) cites no issue/, "(a) the missing issue");
  assert.match(text, /commit-citations \(G28\): commit [0-9a-f]{12} \(Move the pin and touch the lock\) changes code or behaviour but has no `Contract:/, "(b) the missing Contract line, in the same pass");
  assert.match(text, /notice-lock-digest \(CA-14\)/, "(d) the stale notice digest, in the same pass");
});

test("a commit message missing the issue and the contract line reports both problems", () => {
  const found = commitMessageProblems({ message: "A code change", files: ["src/a.mjs"], readContract: () => null });
  assert.equal(found.length, 2);
  assert.match(found[0].problem, /cites no issue/);
  assert.match(found[1].problem, /no `Contract:/);
  assert.equal(commitMessageProblems({ message: "Docs only", files: ["README.md"], readContract: () => null }).length, 1, "a docs-only commit still owes the issue");
});

test("a behind-floor Cargo pin carries the CA-14 hint; an npm pin does not", () => {
  const declared = new Map([["cargo\0rightkit-control", ["=0.6.4"]], ["npm\0@rightkit/qa", ["0.7.0"]]]);
  const [cargo, npm] = withCargoNoticeHint(["rightkit-control pinned 0.6.4 -> latest 0.6.5: run update", "@rightkit/qa pinned 0.7.0 -> latest 0.7.1: run update"], declared);
  assert.match(cargo, /updating Cargo\.lock also changes its sha256: regenerate the cargo licence notices .* CA-14/);
  assert.doesNotMatch(npm, /CA-14/);
});

test("the gate's store read is asked with the compiler tripwire taken out: its launcher folder on PATH would change the key it looks the commit up by", { skip: process.platform === "win32" }, () => {
  const wire = fs.mkdtempSync(path.join(os.tmpdir(), "rk-no-compiler-"));
  try {
    const env = { PATH: `${wire}:/usr/bin:/bin`, RUSTC_WRAPPER: path.join(wire, "rustc-wrapper"), RIGHT_RELEASE_COMPILER_TRIPWIRE: wire, HOME: "/h" };
    assert.deepEqual(withoutTripwire(env, "linux"), { PATH: "/usr/bin:/bin", HOME: "/h" });
    const plain = { PATH: "/usr/bin" };
    assert.equal(withoutTripwire(plain, "linux"), plain, "an environment with no tripwire is passed through");
  } finally { fs.rmSync(wire, { recursive: true, force: true }); }
});

test("reflection: every registered rule is a preflight rule or names the built thing it must open (GC-A15 one build; no rule hides behind the release tier)", async () => {
  const { ARTIFACT_KINDS, COMPILE_TIER_IDS, REQUIRES_ARTIFACT, TIERS, rulesForTier, tierOf } = await import("./app-check.mjs");
  assert.ok(RULES.length >= 60, `the registry is read whole (${RULES.length} rules)`);
  assert.equal(new Set(RULES.map((r) => r.id)).size, RULES.length, "rule ids are unique");
  assert.deepEqual([...TIERS], ["compile", "release"], "--rule-tier stays accepted");
  const outsidePreflight = RULES.filter((r) => !COMPILE_TIER_IDS.has(r.id));
  for (const rule of outsidePreflight) assert.ok(ARTIFACT_KINDS.includes(REQUIRES_ARTIFACT[rule.id]), `${rule.id} runs after preflight, so it must declare requiresArtifact: ${ARTIFACT_KINDS.join(" | ")}`);
  for (const id of Object.keys(REQUIRES_ARTIFACT)) assert.ok(RULES.some((r) => r.id === id) && ARTIFACT_KINDS.includes(REQUIRES_ARTIFACT[id]), `${id} in REQUIRES_ARTIFACT is a registered rule with a valid artifact`);
  assert.equal(rulesForTier("compile").length + outsidePreflight.length, RULES.length);
  assert.equal(RULES.filter((r) => tierOf(r) === "compile").length, COMPILE_TIER_IDS.size);
  for (const id of ["commit-citations", "notice-lock-digest", "qa-stash-ignored", "source-switch-inventory", "trust-policy-exclude", "release-age", "pnpm-node-floor", "shell-csp", "legion-authority-body", "source-closure", "ownership-exceptions", "rightkit-pin-behind-feed"]) assert.ok(COMPILE_TIER_IDS.has(id), `${id} is a preflight rule`);
  console.log(`rules covered by reflection: ${RULES.length} registered, ${COMPILE_TIER_IDS.size} in preflight, ${outsidePreflight.length} artifact-gated`);
});

test("one run over a multi-fault repository returns G28, CA-14 and a moved release-tier rule together, with no early exit masking", (t) => {
  const repo = fixture(t);
  fs.mkdirSync(path.join(repo, ".claude"), { recursive: true });
  fs.writeFileSync(path.join(repo, ".claude", "settings.json"), JSON.stringify({ hooks: { PreToolUse: [{ matcher: "Bash", hooks: [{ type: "command", command: "node node_modules/@rightkit/release/bin/rightkit-agent-hook.mjs" }] }] } }));
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "A later change");
  const rules = RULES.filter((r) => ["commit-citations", "notice-lock-digest", "rightkit-hooks-retired"].includes(r.id));
  const text = runAppCheck({ repo, mode: "worktree", rules }).lines.join("\n");
  for (const id of ["commit-citations (G28)", "notice-lock-digest (CA-14)", "rightkit-hooks-retired"]) assert.match(text, new RegExp(id.replace(/[()]/g, "\\$&")), `${id} is in the one report`);
});

test("guardCommand passes the target app into source-switch-inventory (G31) during doctor and package while keeping clean sibling apps unaffected", async (t) => {
  const { guardCommand } = await import("./app-check.mjs");
  const repo = fs.realpathSync.native(fs.mkdtempSync(path.join(os.tmpdir(), "rk-guard-g31-")));
  t.after(() => fs.rmSync(repo, { recursive: true, force: true }));
  git(repo, "init", "-q", "-b", "main");
  const put = (rel, text) => { fs.mkdirSync(path.dirname(path.join(repo, rel)), { recursive: true }); fs.writeFileSync(path.join(repo, rel), text); };
  put("docs/CONTRACT.md", "# Contract\n\n## Switches\n");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "base (#1)\n\nContract: docs/CONTRACT.md#switches");
  git(repo, "update-ref", "refs/remotes/origin/main", "HEAD");
  const inv = JSON.stringify({ schema: 1, app: "demo", switches: [] });
  put("apps/clean/right-release.config.json", JSON.stringify({ schema: 1, app: "clean", version: "0.1.0", targets: { mac: { signed: true } } }));
  put("apps/clean/switches.json", inv);
  put("apps/clean/src/lib.rs", "pub fn ok() -> u32 { 1 }\n");
  put("apps/broken/right-release.config.json", JSON.stringify({ schema: 1, app: "broken", version: "0.1.0", targets: { mac: { signed: true } } }));
  put("apps/broken/switches.json", inv);
  put("apps/broken/src/lib.rs", "pub fn leak() { let _ = std::env::var(\"UNREGISTERED_G31_GUARD_SWITCH\"); }\n");
  git(repo, "add", "-A");
  git(repo, "commit", "-q", "-m", "Add clean and broken apps (#1)\n\nContract: docs/CONTRACT.md#switches");
  const cleanEnv = Object.fromEntries(Object.entries(process.env).filter(([k]) => !k.startsWith("GATE_") && !k.startsWith("RK_")));
  const onlyG31 = (opts) => runAppCheck({ ...opts, only: ["source-switch-inventory"] });
  const brokenDoctor = guardCommand({ args: ["doctor", "--platform", "mac", "--config", path.join(repo, "apps/broken/right-release.config.json")], cwd: repo, env: cleanEnv, run: onlyG31 });
  assert.ok(brokenDoctor && brokenDoctor.exitCode !== 0, "doctor on an app with an unregistered switch must fail guardCommand");
  assert.match(brokenDoctor.lines.join("\n"), /source-switch-inventory \(G31\).*UNREGISTERED_G31_GUARD_SWITCH/);
  const brokenPackageFromCwd = guardCommand({ args: ["package", "--platform", "mac"], cwd: path.join(repo, "apps/broken"), env: cleanEnv, run: onlyG31 });
  assert.ok(brokenPackageFromCwd && brokenPackageFromCwd.exitCode !== 0, "package run from the app directory must fail guardCommand on G31");
  assert.match(brokenPackageFromCwd.lines.join("\n"), /source-switch-inventory \(G31\).*UNREGISTERED_G31_GUARD_SWITCH/);
  const cleanDoctor = guardCommand({ args: ["doctor", "--platform", "mac", "--config", path.join(repo, "apps/clean/right-release.config.json")], cwd: repo, env: cleanEnv, run: onlyG31 });
  assert.equal(cleanDoctor, null, "clean sibling app must pass guardCommand");
});
