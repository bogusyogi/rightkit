import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  DEFAULT_CRATES, crateList, measureCrate, parseTimeReport, profilesOf, redOnlyTogether, summaryTable, waitingShare, widthOf,
} from "./measure-build.mjs";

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
    assert.deepEqual(phases, ["library-with-dependencies", "library-own", "dependencies (derived)", "clippy", "tests-build", "program alone", "side by side", "side by side (all together)"]);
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
}
