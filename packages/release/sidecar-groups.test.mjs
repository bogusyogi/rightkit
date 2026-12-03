// NN09 for sidecar release builds (stage-sidecar.mjs cargoBinGroups): compatible cargo-bin entries build as one cargo call;
// a dependency-feature difference or a failed check splits with a reported reason (Pulse t7 on 0.6.97: five programs queued
// up to 1262 s behind one workspace lock).
import { test } from "node:test";
import assert from "node:assert/strict";
import { cargoBinGroups } from "./stage-sidecar.mjs";

const entry = (index, pkg, features = [], extra = {}) => ({ index, name: pkg, package: pkg, bin: pkg, profile: "release", features, kind: "cargo-bin", ...extra });
const treeOf = (lines) => ({ status: 0, stdout: lines.join("\n"), stderr: "" });

function ctx(cargoTree) {
  const warnings = [];
  const calls = [];
  return {
    warnings, calls,
    value: {
      appRoot: "/app", env: {}, split: false, target: { triple: "x86_64-pc-windows-msvc", arch: "x64" },
      log: () => {}, warn: (line) => warnings.push(line),
      cargoTree: (cwd, args) => { calls.push(args); return cargoTree(args); },
    },
  };
}
const packagesIn = (args) => args.flatMap((a, i) => (args[i - 1] === "-p" ? [a] : []));

test("entries with the same manifest, target, profile and features build as one group", () => {
  const c = ctx(() => treeOf(["tokio v1.54.1|default,rt", "serde v1.0.0|derive,std"]));
  const groups = cargoBinGroups([entry(0, "pulse-core"), entry(1, "pulse-hub"), entry(2, "pulse-gateway")], c.value);
  assert.deepEqual(groups.map((g) => g.map((e) => e.package)), [["pulse-core", "pulse-hub", "pulse-gateway"]]);
  assert.deepEqual(c.warnings, []);
  assert.ok(c.calls.some((args) => packagesIn(args).length === 3), "the group's own resolution was asked");
});

test("an entry with other feature flags is its own group, asked nothing", () => {
  const c = ctx(() => treeOf(["tokio v1.54.1|default"]));
  const groups = cargoBinGroups([entry(0, "pulse-core"), entry(1, "pulse-engine", ["device-link"]), entry(2, "pulse-hub")], c.value);
  assert.deepEqual(groups.map((g) => g.map((e) => e.package)).sort(), [["pulse-core", "pulse-hub"], ["pulse-engine"]].sort());
  assert.ok(c.calls.every((args) => !packagesIn(args).includes("pulse-engine")), "a lone entry needs no feature check");
});

test("an entry whose dependencies resolve to other features in the group builds alone, and the split says why", () => {
  const c = ctx((args) => {
    const pkgs = packagesIn(args);
    if (pkgs.length === 1 && pkgs[0] === "pulse-core") return treeOf(["tokio v1.54.1|default", "rustls v0.23.0|ring"]);
    if (pkgs.length === 1) return treeOf(["tokio v1.54.1|default"]);
    // Together, pulse-hub turns on rustls/aws-lc-rs, which pulse-core alone does not have.
    return treeOf(["tokio v1.54.1|default", "rustls v0.23.0|aws-lc-rs,ring"]);
  });
  const groups = cargoBinGroups([entry(0, "pulse-core"), entry(1, "pulse-hub"), entry(2, "pulse-gateway")], c.value);
  assert.deepEqual(groups.map((g) => g.map((e) => e.package)), [["pulse-core"], ["pulse-hub", "pulse-gateway"]]);
  assert.equal(c.warnings.length, 1);
  assert.match(c.warnings[0], /NN09 split: pulse-core \(pulse-core\) builds alone; rustls v0\.23\.0 resolves to \[ring\] alone and \[aws-lc-rs,ring\] in the group/);
});

test("when the feature check cannot run, every entry builds alone and the reason is reported", () => {
  const c = ctx(() => ({ status: 101, stdout: "", stderr: "error: no matching package" }));
  const groups = cargoBinGroups([entry(0, "pulse-core"), entry(1, "pulse-hub")], c.value);
  assert.deepEqual(groups.map((g) => g.map((e) => e.package)), [["pulse-core"], ["pulse-hub"]]);
  assert.match(c.warnings[0], /dependency feature check could not run .*cargo tree exit 101.*2 sidecar build\(s\) run alone/);
});
