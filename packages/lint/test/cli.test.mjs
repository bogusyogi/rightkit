import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  jscpdRegressions,
  jscpdTotals,
  knipRegressions,
  knipTotals,
  parseJsonFromStdout,
  validateJscpdBaseline,
  validateKnipBaseline,
} from "../lib/deadcode.mjs";
import { makeRepo, read } from "./helpers.mjs";

const bin = path.join(path.dirname(fileURLToPath(import.meta.url)), "..", "bin", "rightkit-lint.mjs");
const run = (...args) => spawnSync(process.execPath, [bin, ...args], { encoding: "utf8" });

test("no arguments: usage on stderr, exit 64", () => {
  const result = run();
  assert.equal(result.status, 64);
  assert.match(result.stderr, /usage: rightkit-lint/);
});

test("comments and docs reject unknown commands and flags with 64", () => {
  assert.equal(run("comments").status, 64);
  assert.equal(run("comments", "bogus", "--root", ".").status, 64);
  assert.equal(run("comments", "count", "--nope").status, 64);
  assert.equal(run("docs", "bogus").status, 64);
});

test("comments check and count honour --root, not the script location", () => {
  const root = makeRepo({ "a.rs": "// x\nfn a() {}\n" });
  assert.equal(run("comments", "check", "--root", root).status, 1);
  const adopted = run("comments", "check", "--update", "--root", root);
  assert.equal(adopted.status, 0);
  assert.match(adopted.stdout, /baseline written: 1 comment lines in 1 files/);
  assert.equal(JSON.parse(read(root, "ci/comment-baseline.json")).total, 1);
  assert.equal(run("comments", "check", "--root", root).status, 0);
  assert.match(run("comments", "count", "--root", root).stdout, /1\tcomment lines in 1 files/);
  const listed = run("comments", "list", "a.rs", "--root", root);
  assert.equal(JSON.parse(listed.stdout.trim()).id, "a.rs:1");
});

test("docs check and report honour --root", () => {
  const root = makeRepo({ "AGENTS.md": "x".repeat(20) });
  assert.equal(run("docs", "check", "--root", root).status, 1);
  assert.equal(run("docs", "check", "--update", "--root", root).status, 0);
  assert.equal(run("docs", "check", "--root", root).status, 0);
  const report = JSON.parse(run("docs", "report", "--root", root).stdout);
  assert.equal(report.total, 20);
  assert.equal(report.budget.headroom, 0);
});

// deadcode: the knip and jscpd ratchet against a committed baseline.

// An empty knip per-file row exactly as knip 6.34 emits it (all enabled issue
// types present, every value an array).
const emptyKnipRow = (file) => ({
  file,
  binaries: [],
  catalog: [],
  catalogReferences: [],
  dependencies: [],
  devDependencies: [],
  duplicates: [],
  enumMembers: [],
  exports: [],
  files: [],
  namespaceMembers: [],
  optionalPeerDependencies: [],
  types: [],
  unlisted: [],
  unresolved: [],
});

const baseline = {
  knip: {
    binaries: 15,
    catalog: 0,
    catalogReferences: 0,
    cycles: 0,
    dependencies: 0,
    devDependencies: 0,
    duplicates: 1,
    enumMembers: 0,
    exports: 37,
    files: 89,
    namespaceMembers: 0,
    nsExports: 0,
    nsTypes: 0,
    optionalPeerDependencies: 0,
    types: 2,
    unlisted: 0,
    unresolved: 0,
  },
  jscpd: { clones: 112, percentage: 13.73 },
};

// A report that sits exactly at/under baseline: 89 unused files, 37 exports,
// 2 types, 15 binaries, 1 duplicate group (duplicates rows hold one array of
// symbols per group).
const atBaselineKnip = () => ({
  issues: [
    ...Array.from({ length: 89 }, (_, i) => ({
      ...emptyKnipRow(`src/unused-${i}.ts`),
      files: [{ name: `src/unused-${i}.ts` }],
    })),
    {
      ...emptyKnipRow('src/a.ts'),
      exports: Array.from({ length: 37 }, (_, i) => ({ name: `e${i}` })),
      types: [{ name: 'T1' }, { name: 'T2' }],
      binaries: Array.from({ length: 15 }, (_, i) => ({ name: `bin-${i}` })),
      duplicates: [[{ name: 'd1' }, { name: 'd1' }]], // one group, two symbols
    },
  ],
});

test('knip: report at baseline produces no regressions', () => {
  const totals = knipTotals(atBaselineKnip());
  assert.equal(totals.files, 89);
  assert.equal(totals.exports, 37);
  assert.equal(totals.types, 2);
  assert.equal(totals.binaries, 15);
  assert.equal(totals.duplicates, 1); // counts groups, not symbols
  assert.deepEqual(knipRegressions(totals, baseline.knip), []);
});

// Proof 1a: an additional unused file fails (real knip 6.34 issues[].files).
test('knip: additional unused file via issues[].files fails', () => {
  const report = atBaselineKnip();
  report.issues.push({
    ...emptyKnipRow('src/new-dead.ts'),
    files: [{ name: 'src/new-dead.ts' }],
  });
  const regressions = knipRegressions(knipTotals(report), baseline.knip);
  assert.deepEqual(regressions, [{ kind: 'files', actual: 90, allowed: 89 }]);
});

// Proof 1b: unused files reported as a top-level `files` array are still
// counted (knip variants that emit { files: [...], issues: [...] }).
test('knip: additional unused file via top-level files array fails', () => {
  const report = atBaselineKnip();
  // strip per-entry files, move them to top-level like older/other reporters
  for (const entry of report.issues) entry.files = [];
  report.files = Array.from({ length: 90 }, (_, i) => `src/unused-${i}.ts`);
  const totals = knipTotals(report);
  assert.equal(totals.files, 90);
  const regressions = knipRegressions(totals, baseline.knip);
  assert.deepEqual(regressions, [{ kind: 'files', actual: 90, allowed: 89 }]);
});

// Proof 2: additional unused exports / dependencies / types fail.
test('knip: additional unused export fails', () => {
  const report = atBaselineKnip();
  report.issues.push({
    ...emptyKnipRow('src/b.ts'),
    exports: [{ name: 'extra' }],
  });
  const regressions = knipRegressions(knipTotals(report), baseline.knip);
  assert.deepEqual(regressions, [{ kind: 'exports', actual: 38, allowed: 37 }]);
});

test('knip: any new unused dependency fails (baseline 0)', () => {
  const report = atBaselineKnip();
  report.issues.push({
    ...emptyKnipRow('app/package.json'),
    dependencies: [{ name: 'leftpad' }],
  });
  const regressions = knipRegressions(knipTotals(report), baseline.knip);
  assert.deepEqual(regressions, [{ kind: 'dependencies', actual: 1, allowed: 0 }]);
});

test('knip: additional unused type fails', () => {
  const report = atBaselineKnip();
  report.issues.push({ ...emptyKnipRow('src/c.ts'), types: [{ name: 'T3' }] });
  const regressions = knipRegressions(knipTotals(report), baseline.knip);
  assert.deepEqual(regressions, [{ kind: 'types', actual: 3, allowed: 2 }]);
});

// Proof 3: a category knip reports that is ABSENT from the baseline cannot
// silently pass — union comparison defaults it to 0 allowed.
test('knip: issue category absent from baseline fails when observed', () => {
  const slimBaseline = { files: 89 }; // e.g. baseline predates classMembers
  const report = atBaselineKnip();
  report.issues.push({
    file: 'src/d.ts',
    classMembers: [{ name: 'm1' }, { name: 'm2' }],
    unresolved: [{ name: 'gone' }],
  });
  const regressions = knipRegressions(knipTotals(report), slimBaseline);
  const byKind = Object.fromEntries(regressions.map((r) => [r.kind, r]));
  // every observed category absent from the slim baseline fails at allowed:0
  for (const [kind, actual] of [
    ['classMembers', 2],
    ['exports', 37],
    ['types', 2],
    ['binaries', 15],
    ['duplicates', 1],
    ['unresolved', 1],
  ]) {
    assert.deepEqual(byKind[kind], { kind, actual, allowed: 0 });
  }
  // 'files' is in the slim baseline at 89 and was not exceeded — no regression
  assert.equal(byKind.files, undefined);
});

test('knip: baseline category with zero observed is not a regression', () => {
  // baseline allows duplicates:1 but knip observed none — must not fail.
  const totals = knipTotals({ issues: [emptyKnipRow('src/x.ts')] });
  const regressions = knipRegressions(totals, { files: 0, duplicates: 1 });
  assert.deepEqual(regressions, []);
});

test('knip: malformed or incomplete baseline is rejected before comparison', () => {
  assert.throws(() => validateKnipBaseline({ ...baseline.knip, exports: '37' }));
  assert.throws(() => validateKnipBaseline({ ...baseline.knip, files: -1 }));
  const incomplete = { ...baseline.knip };
  delete incomplete.unresolved;
  assert.throws(() => validateKnipBaseline(incomplete));
  assert.throws(() => validateKnipBaseline('89'));
});

// Proof 4: jscpd duplication regressions fail.
test('jscpd: clone count regression fails', () => {
  const totals = jscpdTotals({ statistics: { total: { clones: 113, percentage: 10 } } });
  assert.deepEqual(jscpdRegressions(totals, baseline.jscpd), [
    { kind: 'clones', actual: 113, allowed: 112 },
  ]);
});

test('jscpd: percentage regression beyond tolerance fails', () => {
  const totals = jscpdTotals({
    statistics: { total: { clones: 50, percentage: 13.75 } },
  });
  const regressions = jscpdRegressions(totals, baseline.jscpd);
  assert.equal(regressions.length, 1);
  assert.equal(regressions[0].kind, 'percentage');
});

test('jscpd: within baseline and float tolerance passes', () => {
  const totals = jscpdTotals({
    duplicates: [{}, {}],
    statistics: { total: { clones: 112, percentage: 13.739 } },
  });
  assert.deepEqual(jscpdRegressions(totals, baseline.jscpd), []);
});

test('jscpd: malformed or incomplete baseline is rejected before comparison', () => {
  assert.throws(() => validateJscpdBaseline({ clones: 112 }));
  assert.throws(() => validateJscpdBaseline({ clones: '112', percentage: 13.73 }));
  assert.throws(() => validateJscpdBaseline({ clones: -1, percentage: 13.73 }));
  assert.throws(() => validateJscpdBaseline({ clones: 112, percentage: Infinity }));
});

// Proof 5: tool failure / malformed output is distinguishable (throws → exit 2).
test('parse: empty stdout throws', () => {
  assert.throws(() => parseJsonFromStdout(''));
  assert.throws(() => parseJsonFromStdout('   \n '));
  assert.throws(() => parseJsonFromStdout(undefined));
});

test('parse: non-JSON stdout throws', () => {
  assert.throws(() => parseJsonFromStdout('knip exploded: no config'));
});

test('parse: warnings printed before the JSON still parse', () => {
  const payload = JSON.stringify({ issues: [emptyKnipRow('src/x.ts')] });
  const parsed = parseJsonFromStdout(
    `Warning: deprecated config key\nSome other noise\n${payload}\n`,
  );
  assert.equal(parsed.issues.length, 1);
});

test('parse: garbage after the JSON still parses via last JSON line', () => {
  const payload = JSON.stringify({ issues: [] });
  const parsed = parseJsonFromStdout(`${payload}\ntrailing non-json note\n`);
  assert.deepEqual(parsed, { issues: [] });
});

test('jscpd: missing statistics.total throws (→ exit 2 path)', () => {
  assert.throws(() => jscpdTotals({}));
  assert.throws(() => jscpdTotals({ statistics: {} }));
  assert.throws(() => jscpdTotals({ statistics: { total: { clones: 1 } } }));
  assert.throws(() =>
    jscpdTotals({ statistics: { total: { clones: 'x', percentage: 1 } } }),
  );
  assert.throws(() =>
    jscpdTotals({ statistics: { total: { clones: -1, percentage: 1 } } }),
  );
  assert.throws(() =>
    jscpdTotals({ statistics: { total: { clones: 1, percentage: Infinity } } }),
  );
});
