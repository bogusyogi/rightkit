import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { check, deadRefs, duplicateBullets, globToRegExp, proseFiles, report } from "../lib/docs.mjs";
import { makeRepo, read, write } from "./helpers.mjs";

const baseline = (root) => JSON.parse(read(root, "ci/text-baseline.json"));

test("prose file globs: defaults and include", () => {
  const files = ["AGENTS.md", "pkg/CLAUDE.md", "AGENTS.override.md", "skills/x/SKILL.md", ".cursor/rules/a.mdc", "docs/agent-rules/a/b.md", "docs/agent-rules/a.txt", "README.md", "docs/extra.md"];
  assert.deepEqual(proseFiles(files), ["AGENTS.md", "pkg/CLAUDE.md", "AGENTS.override.md", "skills/x/SKILL.md", ".cursor/rules/a.mdc", "docs/agent-rules/a/b.md"]);
  assert.deepEqual(proseFiles(files, ["docs/*.md"]).slice(-1), ["docs/extra.md"]);
  assert.equal(globToRegExp("a/**/b.md").test("a/b.md"), true);
  assert.equal(globToRegExp("a/*.md").test("a/x/y.md"), false);
});

test("docs budget: adoption writes the baseline; growth fails; --update only lowers", () => {
  const root = makeRepo({ "AGENTS.md": "x".repeat(100) });
  assert.equal(check(root).code, 1);
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(baseline(root).files, { "AGENTS.md": 100 });
  assert.equal(baseline(root).total, 100);
  assert.equal(check(root).code, 0);

  write(root, "AGENTS.md", "x".repeat(150));
  const over = check(root);
  assert.equal(over.code, 1);
  assert.match(over.err.join("\n"), /OVER AGENTS\.md: 100 bytes allowed, 150 found/);
  const raised = check(root, { update: true });
  assert.equal(raised.code, 1);
  assert.match(raised.err.join("\n"), /RAISED AGENTS\.md/);
  assert.deepEqual(baseline(root).files, { "AGENTS.md": 100 });

  write(root, "AGENTS.md", "x".repeat(50));
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(baseline(root).files, { "AGENTS.md": 50 });
  assert.equal(baseline(root).total, 50);
});

test("docs budget: a file missing from the baseline fails, and --update does not add it", () => {
  const root = makeRepo({ "AGENTS.md": "x".repeat(10) });
  check(root, { update: true });
  write(root, "docs/agent-rules/new.md", "y".repeat(10));
  const fresh = check(root);
  assert.equal(fresh.code, 1);
  assert.match(fresh.err.join("\n"), /docs\/agent-rules\/new\.md: 10 bytes, not in the baseline/);
  assert.equal(check(root, { update: true }).code, 1);
  assert.deepEqual(baseline(root).files, { "AGENTS.md": 10 });
});

test("docs budget: --update drops deleted files; the total is a budget of its own", () => {
  const root = makeRepo({ "AGENTS.md": "x".repeat(10), "CLAUDE.md": "y".repeat(10) });
  check(root, { update: true });
  assert.equal(baseline(root).total, 20);
  rmSync(path.join(root, "CLAUDE.md"));
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(baseline(root).files, { "AGENTS.md": 10 });
  assert.equal(baseline(root).total, 10);

  write(root, "ci/text-baseline.json", `${JSON.stringify({ ...baseline(root), total: 5 }, null, 1)}\n`);
  const tight = check(root);
  assert.equal(tight.code, 1);
  assert.match(tight.err.join("\n"), /OVER total: 5 bytes allowed, 10 found/);
  assert.equal(check(root, { update: true }).code, 1);
  assert.equal(baseline(root).total, 5);
});

test("dead references: missing paths fail; existing paths, urls, packages and fenced code do not", () => {
  const root = makeRepo({
    "AGENTS.md": [
      "See `docs/missing.md`, `AGENTS.md`, `src/real.mjs` and `real.mjs`.",
      "Packages `@rightkit/lint`, urls `https://x.test/a.md`, `std::fs::read`, `pulse chat send`.",
      "```",
      "`docs/ghost.md`",
      "```",
      "Also `./src/real.mjs`, `src/`, `and/or`, `Node.js`.",
      "",
    ].join("\n"),
    "src/real.mjs": "export {};\n",
  });
  const result = check(root, { update: true });
  const err = result.err.join("\n");
  assert.equal(result.code, 1);
  assert.match(err, /DEAD AGENTS\.md:1: `docs\/missing\.md`/);
  assert.doesNotMatch(err, /ghost/);
  assert.doesNotMatch(err, /DEAD AGENTS\.md:\d+: `(AGENTS\.md|src\/real\.mjs|real\.mjs|@rightkit\/lint|and\/or|Node\.js|src\/|\.\/src\/real\.mjs)`/);
  assert.equal((err.match(/^DEAD /gm) ?? []).length, 1);
});

test("dead references: resolve against the root or the file's own folder", () => {
  const root = mkdtempSync(path.join(os.tmpdir(), "rightkit-lint-docs-"));
  write(root, "docs/guide.md", "x\n");
  write(root, "docs/agent-rules/a.md", "x\n");
  const context = { basenames: new Set(["guide.md", "a.md"]), ignoreRefs: ["^skip/"] };
  const hits = deadRefs(root, "docs/agent-rules/a.md", "`../guide.md` `docs/guide.md` `nope/x.md` `skip/y.md` `guide.md` `gone.md`\n", context);
  assert.deepEqual(hits.map((h) => h.ref), ["nope/x.md", "gone.md"]);
});

test("duplicate bullets across two source files fail; the same file, short bullets and fences do not", () => {
  const dupes = duplicateBullets([
    { file: "a.md", text: "- Keep every comment out of the code base\n- ok\n" },
    { file: "b.md", text: "- keep  every comment OUT of the code base\n- ok\n" },
  ]);
  assert.equal(dupes.length, 1);
  assert.deepEqual(dupes[0].places, [{ file: "a.md", line: 1 }, { file: "b.md", line: 1 }]);
  assert.equal(duplicateBullets([{ file: "a.md", text: "- Keep every comment out of the code base\n- Keep every comment out of the code base\n" }]).length, 0);
  assert.equal(duplicateBullets([{ file: "a.md", text: "```\n- Keep every comment out of the code base\n```\n" }, { file: "b.md", text: "- Keep every comment out of the code base\n" }]).length, 0);
});

test("duplicate bullets: generated files are skipped", () => {
  const bullet = "- Keep every comment out of the code base\n";
  const root = makeRepo({ "AGENTS.md": bullet, "docs/agent-rules/gen.md": bullet });
  const first = check(root, { update: true });
  assert.equal(first.code, 1);
  assert.match(first.err.join("\n"), /DUPLICATE "keep every comment out of the code base": AGENTS\.md:1, docs\/agent-rules\/gen\.md:1/);
  write(root, "ci/text-baseline.json", `${JSON.stringify({ ...baseline(root), generated: ["docs/agent-rules/gen.md"] }, null, 1)}\n`);
  assert.equal(check(root).code, 0);
  assert.deepEqual(baseline(root).generated, ["docs/agent-rules/gen.md"]);
  assert.equal(check(root, { update: true }).code, 0);
  assert.deepEqual(baseline(root).generated, ["docs/agent-rules/gen.md"]);
});

test("report: bytes, headroom and prose files with zero reads", () => {
  const root = makeRepo({ "AGENTS.md": "x".repeat(40), "docs/agent-rules/a.md": "y".repeat(10) });
  check(root, { update: true });
  write(root, "AGENTS.md", "x".repeat(30));
  const none = JSON.parse(report(root).out[0]);
  assert.equal(none.total, 40);
  assert.equal(none.budget.total, 50);
  assert.equal(none.budget.headroom, 10);
  assert.equal(none.reads, null);
  assert.deepEqual(none.files.map((f) => [f.path, f.bytes, f.budget, f.headroom]), [
    ["AGENTS.md", 30, 40, 10],
    ["docs/agent-rules/a.md", 10, 10, 0],
  ]);

  write(root, ".git/legion/reads.jsonl", `${JSON.stringify({ path: "AGENTS.md" })}\nnot json\n${JSON.stringify({ path: path.join(root, "AGENTS.md") })}\n`);
  const withReads = JSON.parse(report(root).out[0]);
  assert.deepEqual(withReads.reads.zeroReads, ["docs/agent-rules/a.md"]);
});
