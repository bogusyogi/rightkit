import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  DEFAULT_CRATES, crateList, differingFeatures, fitSize, gateFeatures, measureCrate, measureTogether, parseFeatureTree, parseTimeReport, profilesOf,
  exitCodeOf, redOnlyTogether, sizesOf, summaryTable, togetherSummary, waitingShare, widthOf,
} from "./measure-build.mjs";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

test("the default crates are the twenty of plan part 3, each rightkit-<name>", () => {
  assert.equal(DEFAULT_CRATES.length, 20);
  assert.ok(DEFAULT_CRATES.every((name) => /^rightkit-[a-z0-9-]+$/.test(name)));
  assert.equal(crateList("").length, 20);
  assert.ok(DEFAULT_CRATES.includes("rightkit-repo-graph"));
});

test("a named list is kept in order, and a name that is not rightkit-<name> or repeated is refused", () => {
  assert.deepEqual(crateList("rightkit-logs rightkit-http"), ["rightkit-logs", "rightkit-http"]);
  assert.throws(() => crateList("logs"), /not rightkit-<name> crates: logs/);
  assert.throws(() => crateList("rightkit-logs rightkit-logs"), /named twice/);
});

test("both profiles are measured, release first; one profile is measured alone", () => {
  assert.deepEqual(profilesOf("both"), ["release", "dev"]);
  assert.deepEqual(profilesOf("dev"), ["dev"]);
});

test("programs side by side take half the cores, and at least one", () => {
  assert.equal(widthOf(8), 4);
  assert.equal(widthOf(3), 1);
  assert.equal(widthOf(1), 1);
});

test("the waiting share is 1 - CPU / (wall x threads), and null when a time is missing", () => {
  assert.equal(waitingShare(5, 10, 1), 0.5);
  assert.equal(waitingShare(8, 2, 4), 0);
  assert.equal(waitingShare(null, 10, 4), null);
  assert.equal(waitingShare(1, 0, 4), null);
});

test("CPU time is the user and system seconds of a POSIX time report, the last one given", () => {
  assert.equal(parseTimeReport("program output\nreal 1.00\nuser 0.50\nsys 0.25\n"), 0.75);
  assert.equal(parseTimeReport("real 1.00\nuser 0.10\nsys 0.00\nuser 2.00\nsys 1.00\n"), 3);
  assert.equal(parseTimeReport("no report here"), null);
});

test("a program is red only side by side when it passed alone and failed together", () => {
  const serial = [{ name: "a", code: 0 }, { name: "b", code: 0 }];
  const together = [{ name: "a", code: 0 }, { name: "b", code: 1 }, { name: "c", code: 1 }];
  assert.deepEqual(redOnlyTogether(serial, together), ["b"]);
  assert.deepEqual(redOnlyTogether(serial, [{ name: "a", code: 0 }, { name: "b", code: 0 }]), []);
});

test("the summary table names each row and says when nothing was red only side by side", () => {
  const text = summaryTable({ linking: "not measured", red_only_together: [], rows: [{ crate: "rightkit-logs", profile: "release", phase: "clippy",
    program: "", wall: 1, cpu: 2, share_waiting: 0.1, status: "pass" }] });
  assert.match(text, /\| rightkit-logs \| release \| clippy \|  \| 1 \| 2 \| 0.1 \| pass \|/);
  assert.match(text, /Red only side by side: none\./);
});

// A stand-in cargo and stand-in programs (POSIX only): the phases, their order, and a program red only side by side.
// Stand-in programs clash on one TCP port: two side by side, one is refused; each alone binds and passes.
if (process.platform !== "win32") {
  test("a crate's phases are measured in order with a stand-in cargo, and a program that fails only together is named", async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "measure-build-"));
    const crateDir = path.join(dir, "crate");
    fs.mkdirSync(path.join(crateDir, "src"), { recursive: true });
    fs.writeFileSync(path.join(crateDir, "Cargo.toml"), "[package]\nname = \"rightkit-demo\"\n");
    fs.writeFileSync(path.join(crateDir, "src", "lib.rs"), "\n");
    // Each stand-in program listens on one TCP port for 0.8 s, and writes start and end to events.log in its folder. Two at once
    // clash on the port: the second is refused. Alone, each binds and passes.
    const port = 40000 + Math.floor(Math.random() * 20000);
    const program = (name) => {
      const file = path.join(dir, name);
      fs.writeFileSync(file, [
        `#!${process.execPath}`,
        'const fs = require("node:fs");',
        'const net = require("node:net");',
        `const name = ${JSON.stringify(name)};`,
        'if (process.env.CARGO_MANIFEST_DIR !== process.argv[1].replace(/[^/]*$/, "crate")) process.exit(3); // cargo gives every test its crate folder',
        'fs.appendFileSync("events.log", `start ${name}\\n`);',
        'const server = net.createServer();',
        'server.once("error", () => { fs.appendFileSync("events.log", `refused ${name}\\n`); process.exit(1); });',
        `server.listen(${port}, "127.0.0.1", () => setTimeout(() => server.close(() => { fs.appendFileSync("events.log", \`end \${name}\\n\`); process.exit(0); }), 800));`,
        "",
      ].join("\n"));
      fs.chmodSync(file, 0o755);
      return file;
    };
    const alpha = program("alpha"), beta = program("beta");
    const cargo = path.join(dir, "cargo");
    fs.writeFileSync(cargo, [
      "#!/bin/sh",
      'case "$1" in',
      `  metadata) printf '%s' '{"packages":[{"name":"rightkit-demo","manifest_path":"${path.join(crateDir, "Cargo.toml")}"}]}' ;;`,
      `  test) printf '%s\\n' '{"reason":"compiler-artifact","profile":{"test":true},"target":{"name":"alpha","kind":["test"]},"executable":"${alpha}"}'`,
      `        printf '%s\\n' '{"reason":"compiler-artifact","profile":{"test":true},"target":{"name":"beta","kind":["test"]},"executable":"${beta}"}' ;;`,
      "  *) exit 0 ;;",
      "esac",
      "",
    ].join("\n"));
    fs.chmodSync(cargo, 0o755);
    const out = path.join(dir, "out");
    fs.mkdirSync(out);
    const result = await measureCrate({ crate: "rightkit-demo", profile: "dev", system: "linux", commit: "a".repeat(40), root: dir, out, cargo, width: 2 });
    const phases = [...new Set(result.rows.map((r) => r.phase))];
    assert.deepEqual(phases, ["library-with-dependencies", "library-own", "dependencies (derived)", "clippy", "tests-build", "doc-examples", "program alone", "side by side", "side by side (all together)"]);
    assert.ok(result.rows.filter((r) => r.phase === "program alone").every((r) => r.status === "pass"));
    assert.equal(result.red_only_together.length, 1, "exactly one of the two programs fails side by side");
    assert.ok(["alpha (test)", "beta (test)"].includes(result.red_only_together[0].program));
    // both were started before the clash: since the last program ended, two starts come before the first refusal
    const events = fs.readFileSync(path.join(crateDir, "events.log"), "utf8").trim().split("\n");
    const refused = events.findIndex((line) => line.startsWith("refused "));
    assert.ok(refused > 0, "a program was refused on the port");
    const sinceEnd = events.slice(0, refused).reduce((acc, line) => (line.startsWith("end ") ? [] : [...acc, line]), []);
    assert.equal(sinceEnd.filter((line) => line.startsWith("start ")).length, 2, `both must start before one ends: ${events.join(" | ")}`);
    assert.equal(result.linking, "not measured");
    assert.equal(JSON.parse(fs.readFileSync(path.join(out, "measure-build.json"), "utf8")).schema, "rightkit.measure-build/1");
  });

  // cargo metadata of a large workspace answers with more than execFile's default 1 MB buffer: the answer is read whole.
  test("a cargo metadata answer of 2 MB is read whole, and the crate is measured from it", async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "measure-build-"));
    const crateDir = path.join(dir, "crate");
    fs.mkdirSync(path.join(crateDir, "src"), { recursive: true });
    fs.writeFileSync(path.join(crateDir, "Cargo.toml"), "[package]\nname = \"rightkit-demo\"\n");
    fs.writeFileSync(path.join(crateDir, "src", "lib.rs"), "\n");
    const cargo = path.join(dir, "cargo");
    const manifest = path.join(crateDir, "Cargo.toml");
    fs.writeFileSync(cargo, [
      "#!/bin/sh",
      'case "$1" in',
      `  metadata) printf '%s' '{"packages":[{"name":"rightkit-demo","manifest_path":"${manifest}","description":"'; head -c 2097152 /dev/zero | tr '\\0' x; printf '%s' '"}]}' ;;`,
      "  *) exit 0 ;;",
      "esac",
      "",
    ].join("\n"));
    fs.chmodSync(cargo, 0o755);
    const out = path.join(dir, "out");
    fs.mkdirSync(out);
    const result = await measureCrate({ crate: "rightkit-demo", profile: "dev", system: "linux", commit: "a".repeat(40), root: dir, out, cargo, width: 1 });
    assert.ok(result.rows.some((r) => r.phase === "library-with-dependencies"), "the phases were measured after the metadata was read");
  });
}

test("together: the sizes are 5, 10 and 20 that fit the list, and the whole list when it is under 5", () => {
  assert.deepEqual(sizesOf(20), [5, 10, 20]);
  assert.deepEqual(sizesOf(12), [5, 10]);
  assert.deepEqual(sizesOf(7), [5]);
  assert.deepEqual(sizesOf(3), [3]);
});

test("together: a size is left out when its predicted time, from the one before, ends past the limit", () => {
  assert.deepEqual(fitSize({ prevTotal: 100, prevSize: 5, size: 10, elapsed: 1000, limit: 3600 }), { fits: true, predicted: 200, end: 1200 });
  assert.equal(fitSize({ prevTotal: 100, prevSize: 5, size: 20, elapsed: 3300, limit: 3600 }).fits, false);
});

test("together: the features of a cargo tree answer are read per package, with the union of its features", () => {
  const map = parseFeatureTree("rightkit-a v0.1.0 (/x) default,std\nshared v1.0.0 f1\nshared v1.0.0 f2\n\n");
  assert.deepEqual([...map.keys()], ["rightkit-a v0.1.0", "shared v1.0.0"]);
  assert.deepEqual([...map.get("shared v1.0.0")], ["f1", "f2"]);
  assert.deepEqual([...map.get("rightkit-a v0.1.0")], ["default", "std"]);
});

test("together: a package whose features differ between a crate alone and the set is named with that crate", () => {
  const alone = [{ crate: "rightkit-a", map: parseFeatureTree("shared v1.0.0 f1\n") }];
  const together = parseFeatureTree("shared v1.0.0 f1,f2\n");
  assert.deepEqual(differingFeatures(alone, together), [{ crate: "rightkit-a", package: "shared v1.0.0", alone: "f1", together: "f1,f2" }]);
  assert.deepEqual(differingFeatures(alone, parseFeatureTree("shared v1.0.0 f1\n")), []);
});

// Stand-in cargo, POSIX only: the builds print one compiling line for each package they are asked for, and a tree of the set
// has one more feature on the shared package than a tree of one crate.
if (process.platform !== "win32") {
  test("together: one by one and one call build the same units, and the feature question names the shared package", async () => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), "measure-together-"));
    const cargo = path.join(dir, "cargo");
    fs.writeFileSync(cargo, [
      "#!/bin/sh",
      'if [ "$1" = tree ]; then',
      '  n=0; names=""; prev=""',
      '  for a in "$@"; do',
      '    if [ "$prev" = "-p" ]; then n=$((n+1)); names="$names $a"; fi',
      '    prev="$a"',
      "  done",
      '  for c in $names; do echo "$c v0.1.0 (/x) default"; done',
      '  if [ "$n" -gt 1 ]; then echo "shared v1.0.0 f1,f2"; else echo "shared v1.0.0 f1"; fi',
      "  exit 0",
      "fi",
      'prev=""',
      'for a in "$@"; do',
      '  if [ "$prev" = "-p" ]; then echo "   Compiling $a v0.1.0 (/x)" >&2; fi',
      '  prev="$a"',
      "done",
      "exit 0",
      "",
    ].join("\n"));
    fs.chmodSync(cargo, 0o755);
    const out = path.join(dir, "out");
    fs.mkdirSync(out);
    const crates = ["rightkit-a", "rightkit-b", "rightkit-c", "rightkit-d", "rightkit-e"];
    const result = await measureTogether({ crates, system: "linux", commit: "a".repeat(40), root: dir, out, cargo });
    assert.deepEqual(result.sizes, [5]);
    assert.deepEqual(result.left_out, []);
    const compiled = (variant) => result.rows.filter((r) => r.variant === variant).reduce((sum, r) => sum + r.compiler_processes, 0);
    assert.equal(compiled("one-by-one"), 15, "five crates, three steps each");
    assert.equal(compiled("one-cargo-call"), 15, "the same units in one call per step");
    assert.ok(result.rows.every((r) => r.status === "pass"));
    assert.deepEqual(result.features[0].differing_packages, ["shared v1.0.0"]);
    assert.equal(result.features[0].differing.length, 5, "one entry for each crate that has the package");
    assert.match(togetherSummary(result), /Packages whose features differ: shared v1.0.0/);
    assert.equal(JSON.parse(fs.readFileSync(path.join(out, "measure-build.json"), "utf8")).mode, "together");
  });
}

test("a crate is built with the features .gate.toml names for it, and only those", () => {
  const toml = ["[workspace.rightkit-a]", 'dir = "crates/rightkit-a"', "[workspace.rightkit-b]", "# note", 'features = "one,two"', "", "[workspace.rightkit-c]", 'features = "three"'].join("\n");
  assert.equal(gateFeatures(toml, "rightkit-a"), "");
  assert.equal(gateFeatures(toml, "rightkit-b"), "one,two");
  assert.equal(gateFeatures(toml, "rightkit-c"), "three");
  assert.equal(gateFeatures(toml, "rightkit-d"), "");
});
test("a result is green only when no row failed: a failed phase, lint, test or program ends with a failure code", () => {
  assert.equal(exitCodeOf({ rows: [{ status: "pass" }, { status: "derived" }] }), 0);
  assert.equal(exitCodeOf({ rows: [{ status: "pass" }, { status: "fail" }] }), 1);
});
// The command line itself, with a stand-in build tool first on PATH (POSIX only): a red build exits non-zero, a green one with 0.
if (process.platform !== "win32") {
  for (const [verdict, code] of [["fail", 1], ["pass", 0]]) {
    test(`the measure command exits ${code} when the stand-in build tool's builds ${verdict}`, () => {
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), "measure-cli-"));
      const crateDir = path.join(dir, "crate");
      fs.mkdirSync(path.join(crateDir, "src"), { recursive: true });
      fs.writeFileSync(path.join(crateDir, "Cargo.toml"), "[package]\nname = \"rightkit-demo\"\n");
      fs.writeFileSync(path.join(crateDir, "src", "lib.rs"), "\n");
      const bin = path.join(dir, "bin");
      fs.mkdirSync(bin);
      const manifest = path.join(crateDir, "Cargo.toml");
      const tool = path.join(bin, "cargo");
      fs.writeFileSync(tool, [
        "#!/bin/sh",
        'case "$1" in',
        `  metadata) printf '%s' '{"packages":[{"name":"rightkit-demo","manifest_path":"${manifest}"}]}' ;;`,
        `  *) exit ${verdict === "fail" ? 1 : 0} ;;`,
        "esac",
        "",
      ].join("\n"));
      fs.chmodSync(tool, 0o755);
      const script = fileURLToPath(new URL("./measure-build.mjs", import.meta.url));
      const out = path.join(dir, "out");
      const run = spawnSync(process.execPath, [script, "run", "--crate", "rightkit-demo", "--profile", "dev", "--system", "linux", "--commit", "a".repeat(40), "--out", out, "--root", dir], {
        cwd: dir, env: { ...process.env, PATH: `${bin}${path.delimiter}${process.env.PATH}`, GITHUB_STEP_SUMMARY: "" }, encoding: "utf8",
      });
      assert.equal(run.status, code, run.stderr);
      assert.ok(fs.existsSync(path.join(out, "measure-build.json")), "the JSON is written either way");
    });
  }
}
