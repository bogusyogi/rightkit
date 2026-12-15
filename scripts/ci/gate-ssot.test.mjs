// Protect the triage and test references without requiring the archive, network
// or a second checkout in preflight. This never awards a gate pass.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { GATE_COMMIT } from "../../packages/release/gate/gate-pin.mjs";
import { baseline, engineCases, linuxJourneys, rightkitCases } from "./gate-regressions.mjs";

const root = fileURLToPath(new URL("../../", import.meta.url));
const ledger = readFileSync(resolve(root, "docs/gate-acceptance/README.md"), "utf8");
const engine = "2b4e86a265c54dad2fd7fe819e507c246917efff";
const snapshot = "e7e87f35dd75f991b495caa1420407f3c96ee189";
const last = 214;
const files = new Map();

function checkLocal(id, url, name) {
  assert.match(url, /^\.\.\/\.\.\/(?:scripts\/ci|packages\/(?:ci|release))\/(?:[\w-]+\/)*(?:[\w-]+\.test|gate-native-journey)\.mjs$/, id);
  const path = resolve(root, url.slice(6));
  if (!files.has(path)) files.set(path, readFileSync(path, "utf8").split(/\r?\n/));
  const lines = files.get(path);
  if (url.endsWith("/gate-ssot-cases.test.mjs")) {
    assert.ok(name.split(" ").includes(id), id + " cites another case");
    assert.ok(lines.some(line => line.startsWith('test("' + name + '",')), id + " missing case");
  }
  const found = name === "nativeJourney"
    ? lines.some(line => /^export async function nativeJourney\(/.test(line))
    : name.length >= 16 && lines.some(line => /^\s*test\(["'`]/.test(line) && line.trim().slice(6).startsWith(name));
  assert.ok(found, id + " missing local test: " + name);
}

function validate(text) {
  assert.ok(text.includes("/rustright-archive/blob/" + snapshot + "/"), "wrong archive revision");
  const rows = new Map();
  for (const line of text.split(/\r?\n/).filter(s => s.startsWith("| L"))) {
    const columns = line.split("|").map(s => s.trim());
    const [, id, disposition, area, observation, requirement, proof] = columns;
    assert.equal(columns.length, 8, id);
    assert.match(id, /^L(?:0|[1-9]\d*)$/);
    assert.ok(!rows.has(id), "duplicate " + id);
    assert.match(disposition, /^(Active|Revised|Unresolved|Outside)$/, id);
    assert.match(area, /^(Review|Release|Native|CI|Diagnostics|Compile|Lifecycle|Preflight)$/, id);
    assert.ok(observation && requirement, id);
    const level = proof.split(" ")[0];
    assert.match(level, /^(Replay|Source|Partial|Gap|Excluded)$/, id);
    assert.equal(level === "Excluded", disposition === "Outside", id);
    const matches = [...proof.matchAll(/ \[(RR|RE|RK|caught)\]\((\S+) "([^"]+)"\)/g)];
    assert.equal(level + matches.map(m => m[0]).join(""), proof, id + " malformed evidence link");
    const tests = new Set(), faults = new Set();
    for (const [, kind, url, name] of matches) {
      if (kind === "RK") checkLocal(id, url, name);
      if (kind === "RR") {
        const base = "https://github.com/bogusyogi/rustright/blob/" + engine + "/";
        assert.ok(url.startsWith(base), id);
        assert.match(url.slice(base.length), /^(qualification-gate\/src|testkit)\/(?:[\w-]+\/)*[\w-]+_test\.go#L[1-9]\d*$/, id);
        assert.match(name, /^Test\w+$/, id);
      }
      if (kind === "RE") {
        // A test in the engine commit this checkout pins. The engine's own qualification runs it on Windows and
        // macOS; the native replay here selects RR links only, so an RE link adds nothing to that run.
        const base = "https://github.com/bogusyogi/rustright/blob/" + GATE_COMMIT + "/";
        assert.ok(url.startsWith(base), id + " cites an engine commit this checkout does not pin");
        assert.match(url.slice(base.length), /^(qualification-gate\/src|testkit)\/(?:[\w-]+\/)*[\w-]+_test\.go#L[1-9]\d*$/, id);
        assert.match(name, /^Test\w+$/, id);
      }
      if (kind === "caught") {
        assert.match(url, /^https:\/\/github\.com\/bogusyogi\/rustright\/actions\/runs\/49186389374\/job\/151310956(?:610|776|778|794|865|898)$/, id);
        assert.match(name, /^[a-z0-9-]+$/, id);
        faults.add(name);
      } else tests.add(name);
    }
    assert.equal(matches.length > 0, level !== "Gap" && level !== "Excluded", id);
    if (matches.length) assert.ok(tests.size, id + " missing test");
    if (level === "Replay") assert.ok(faults.size, id + " missing replay");
    if (faults.size) assert.ok(matches.some(m => m[1] === "RR") && ["Replay", "Partial"].includes(level), id);
    rows.set(id, { disposition, level, tests, faults, matches });
  }
  for (let n = 0; n <= last; n++) assert.ok(rows.has("L" + n), "missing L" + n);
  assert.equal(rows.size, last + 1, "triage new SSOT entries before updating the baseline");
  for (const disposition of ["Active", "Revised", "Unresolved", "Outside"]) {
    const relevant = [...rows.values()].filter(r => r.disposition === disposition);
    const counts = ["Replay", "Source", "Partial", "Gap", "Excluded"].map(level => relevant.filter(r => r.level === level).length);
    assert.ok(text.includes("| " + [disposition, ...counts, relevant.length].join(" | ") + " |"), "recount " + disposition);
  }
  return rows;
}

test("SSOT retains every observation and names existing local checks", () => {
  assert.equal(baseline, "ddcdf22ea85ffda0318531b54043aba8fb6a4dc227e8d4891c2c6aed4426d8c1",
    "SSOT decisions or named controls changed. Review the row diff before changing the baseline.");
  assert.equal(rightkitCases().length, 94);
  assert.equal(linuxJourneys().length, 5);
  assert.equal(engineCases("win32").length, 93);
  assert.equal(engineCases("darwin").length, 95);
  const rows = validate(ledger);
  for (const id of ["L24", "L27", "L67", "L112", "L124", "L128", "L182"]) {
    assert.equal(rows.get(id).disposition, "Revised", id + " must retain the changed policy");
  }
  for (const [id, fault] of [["L24", "two-compiles-at-once"], ["L66", "tests-hold-the-broker"],
    ["L75", "second-commit-refused"], ["L128", "build-folder-not-shared"]]) {
    assert.ok(rows.get(id).faults.has(fault), id + " lost its fault replay");
  }
  for (const id of ["L186", "L188", "L200", "L204"]) {
    assert.ok(rows.get(id).tests.has("nativeJourney"), id + " lost the packaged test");
  }
  for (const id of ["L34", "L45", "L46", "L47", "L87", "L93", "L101", "L171"]) {
    assert.ok(rows.get(id).matches.some(m => m[2].endsWith("/gate-ssot-cases.test.mjs")), id + " lost its executable case");
  }
});

test("each non-gap SSOT reference group retains a runnable control or an explicit hosted journey", () => {
  const local = new Set([...rightkitCases(), ...linuxJourneys()]);
  const native = new Set([...engineCases("win32"), ...engineCases("darwin")]);
  const gaps = [];
  for (const [id, { matches, level }] of validate(ledger)) {
    if (level === "Excluded") continue;
    if (level === "Gap") { gaps.push(id); continue; }
    const selected = matches.some(([, kind, url, name]) => {
      if (kind === "RE") return true;
      if (kind === "RR") {
        const file = url.split("/qualification-gate/src/")[1];
        return file && native.has(["gate", ...file.split("/").slice(0, -1)].join("/") + ":" + name);
      }
      if (kind !== "RK") return false;
      const file = url.slice(6);
      if (file === "scripts/ci/gate-native-journey.mjs" || file === "scripts/ci/hosted/gate-harness-cleanup.test.mjs") return true;
      return ["windows", "macos"].every(host => local.has(file + ":" + name.replace("${host}", host)));
    });
    assert.ok(selected, id + " has references but no selected regression control");
  }
  // Selection proves no behavior. Keep the remaining gaps visible even on a green run. Six of the eight
  // historical gaps gained a test of their own on 14 December 2026; L28 and L80 cite only journeys that
  // existed while they were gaps, so they stay gaps until a test reproduces them.
  assert.deepEqual(gaps, ["L28", "L80"]);
});

test("preflight covers the matrix and every local test file the matrix reads", () => {
  const gate = JSON.parse(readFileSync(resolve(root, "gate.json"), "utf8"));
  const file = "scripts/ci/gate-ssot.test.mjs";
  const holders = gate.checks.filter(s => s.cmd?.split(/\s+/).includes(file));
  assert.equal(holders.length, 1, "the matrix test must run exactly once");
  const sources = [...ledger.matchAll(/\[RK\]\(\.\.\/\.\.\/(\S+)/g)].map(m => m[1]);
  for (const source of new Set([file, "gate.json", "docs/gate-acceptance/README.md", ...sources])) {
    assert.ok(holders[0].reads.some(p => p === source || source.startsWith(p + "/")), "preflight ignores " + source);
  }
});

test("SSOT missing rows, duplicates, invented references and unsupported replay claims fail", () => {
  const row = ledger.match(/^\| L75 .*$/m)[0];
  assert.throws(() => validate(ledger.replace(row, "")), /missing L75/);
  assert.throws(() => validate(ledger + "\n" + row), /duplicate L75/);
  assert.throws(() => validate(ledger.replace('"nativeJourney"', '"This test does not exist"')), /missing local test/);
  assert.throws(() => validate(ledger.replace('"L46 private', '"L93 private')), /L46 cites another case/);
  assert.throws(() => validate(ledger.replace(row, row.replace(/ \[caught\]\(.+?\)/, ""))), /L75 missing replay/);
  // An engine test is cited at the commit this checkout pins and at no other.
  const pinned = "/rustright/blob/" + GATE_COMMIT + "/";
  assert.ok(ledger.includes("[RE](https://github.com/bogusyogi" + pinned), "no row cites a test of the pinned engine");
  assert.throws(() => validate(ledger.replace(pinned, "/rustright/blob/" + engine + "/")), /cites an engine commit this checkout does not pin/);
});

if (process.env.GATE_SSOT_FILE) test("SSOT matches the exact archive snapshot and its numbered rows", () => {
  const source = readFileSync(process.env.GATE_SSOT_FILE);
  assert.equal(createHash("sha256").update(source).digest("hex"), "0b8af971c54ef9bbfe4ac68d106262deb9f1148b5e502dd32fca9f21bc772c6d");
  const ids = [...source.toString().matchAll(/^\| (L\d+) \|/gm)].map(m => m[1]);
  assert.deepEqual(ids.sort(), [...validate(ledger).keys()].sort());
});

if (process.env.GATE_SSOT_RUSTRIGHT) test("SSOT historical RustRight links resolve to the named tests and fault groups", () => {
  // Resolve the immutable evidence against the actual Git object, even when a
  // later revision has renamed or moved its tests. Never fetch in a check.
  const cache = new Map();
  const read = (file, commit = engine) => {
    const object = commit + ":" + file;
    if (!cache.has(object)) cache.set(object, execFileSync("git", ["--no-lazy-fetch", "show", object], {
      cwd: process.env.GATE_SSOT_RUSTRIGHT, encoding: "utf8", maxBuffer: 32 << 20,
    }));
    return cache.get(object);
  };
  const faults = JSON.parse(read("qualification-gate/src/selfcheck/mutations.json"));
  for (const [id, { matches, tests, faults: names }] of validate(ledger)) {
    for (const [, kind, url, name] of matches) {
      if (kind !== "RR" && kind !== "RE") continue;
      const commit = kind === "RR" ? engine : GATE_COMMIT;
      const [file, n] = url.split(commit + "/")[1].split("#L");
      assert.ok(read(file, commit).split("\n")[Number(n) - 1]?.startsWith("func " + name + "("), id + " " + name);
    }
    for (const name of names) {
      const fault = faults.find(f => f.name === name);
      assert.ok(fault?.tests.length && fault.tests.every(t => tests.has(t)), id + " " + name);
    }
  }
});
