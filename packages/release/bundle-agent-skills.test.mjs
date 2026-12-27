import assert from "node:assert/strict";
import { withoutGit } from "./test-support/fixture-git.mjs";
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const script = fileURLToPath(new URL("./bundle-agent-skills.py", import.meta.url));
const python = process.platform === "win32" ? "python" : "python3";

function fixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), "rk-skills-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const source = path.join(root, "source");
  const write = (file, text) => {
    mkdirSync(path.dirname(path.join(source, file)), { recursive: true });
    writeFileSync(path.join(source, file), text);
  };
  write("skills/notes/SKILL.md", "---\nname: notes\ndescription: Take notes\n---\nbody\n");
  write("skills/notes/reference/more.md", "more\n");
  write("skills/notes/run.sh", "echo\n");
  write("skills/notes/tests/case.md", "case\n");
  write("skills/shell/SKILL.md", "---\nname: shell\neffects:\n  - process-exec\n---\n");
  write("skills/graph/SKILL.md", "---\nname: graph\nhostRequirements:\n  - a graph\n---\n");
  write("skills/_shared/rules.md", "rules\n");
  write("LICENSE", "license\n");
  const git = (...args) => withoutGit(source, args) ? "" : execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", ...args], { cwd: source, encoding: "utf8" }).trim();
  git("init", "-q");
  git("add", "-A");
  git("commit", "-qm", "skills");
  return { root, source, commit: git("rev-parse", "HEAD") };
}

function bundle({ root, source }, commit) {
  const lock = path.join(root, "skills.lock.json");
  writeFileSync(lock, JSON.stringify({ repository: source, tag: "v1", commit, catalogSchema: "example.catalog.v1", catalogSource: "pack" }));
  const out = path.join(root, "out");
  return { out, result: spawnSync(python, [script, "--lock", lock, "--out", out, "--source", source], { encoding: "utf8" }) };
}

test("only phone-capable skills and their text files are bundled, and the catalog lists every skill", (t) => {
  const repo = fixture(t);
  const { out, result } = bundle(repo, repo.commit);
  assert.equal(result.status, 0, result.stderr);
  for (const file of ["notes/SKILL.md", "notes/reference/more.md", "_shared/rules.md", "LICENSE"]) assert.ok(existsSync(path.join(out, file)), file);
  for (const file of ["notes/run.sh", "notes/tests", "shell", "graph"]) assert.ok(!existsSync(path.join(out, file)), file);
  const catalog = JSON.parse(readFileSync(path.join(out, "catalog.json"), "utf8"));
  assert.equal(catalog.schema, "example.catalog.v1");
  assert.deepEqual(catalog.pack, { tag: "v1", commit: repo.commit });
  assert.deepEqual(catalog.skills.map((skill) => [skill.name, skill.runsOn]), [["graph", "computer"], ["notes", "phone"], ["shell", "computer"]]);
  assert.match(catalog.skills[2].reasons[0], /process-exec/);
});

test("an effect written on one line keeps its skill off the phone", (t) => {
  const repo = fixture(t);
  writeFileSync(path.join(repo.source, "skills/shell/SKILL.md"), "---\nname: shell\neffects: [network, process-exec]\n---\n");
  writeFileSync(path.join(repo.source, "skills/graph/SKILL.md"), "---\nname: graph\neffects: process-exec\n---\n");
  const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", ...args], { cwd: repo.source, encoding: "utf8" }).trim();
  git("commit", "-qam", "one line");
  const { out, result } = bundle(repo, git("rev-parse", "HEAD"));
  assert.equal(result.status, 0, result.stderr);
  for (const name of ["shell", "graph"]) assert.ok(!existsSync(path.join(out, name)), name);
});

test("a list of effects it cannot read stops the bundle", (t) => {
  const git = (cwd, ...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", ...args], { cwd, encoding: "utf8" }).trim();
  const bundled = (frontmatter) => {
    const repo = fixture(t);
    writeFileSync(path.join(repo.source, "skills/shell/SKILL.md"), `---\nname: shell\n${frontmatter}\n---\n`);
    git(repo.source, "commit", "-qam", "effects");
    return bundle(repo, git(repo.source, "rev-parse", "HEAD"));
  };
  for (const text of ["effects: [network,\n  process-exec]", "effects: [process-exec", "effects: |\n  process-exec", "effects:\n  kind: process-exec"]) {
    const { result } = bundled(text);
    assert.equal(result.status, 1, text);
    assert.match(result.stderr, /cannot read effects/, text);
  }
  // A comment is not part of a name.
  for (const text of ["effects: [process-exec] # runs git", "effects: process-exec # runs git", "effects: # runs git\n  - process-exec # git", "effects:\n- process-exec"]) {
    const { out, result } = bundled(text);
    assert.equal(result.status, 0, `${text}: ${result.stderr}`);
    assert.ok(!existsSync(path.join(out, "shell")), text);
  }
});

test("a checkout at another commit is refused", (t) => {
  const repo = fixture(t);
  const { out, result } = bundle(repo, "0".repeat(40));
  assert.equal(result.status, 1);
  assert.match(result.stderr, /not the pinned v1/);
  assert.ok(!existsSync(out));
});
