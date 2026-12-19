import assert from "node:assert/strict";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { buildJourney, journeyBuildCommand, listingExecutables, main, parseArgs } from "./qa-journeys-build.mjs";

const BUILD = ["rustright", "cargo", "test", "--no-run", "--message-format=json"];
const REST = ["cargo", "test", "--no-run", "--message-format=json"];
const doc = {
  journey: [
    { id: "J-017", runner: "adapter", adapter: "mac" },
    { id: "J-001", runner: "web", adapter: "x" },
    { id: "J-002", runner: "adapter", adapter: "gone" },
    { id: "J-003", runner: "adapter", adapter: "plain" },
  ],
  adapter: [
    { name: "mac", build: BUILD },
    { name: "plain", build: ["cargo", "test"] },
  ],
};
const listingFor = (exe) => `${JSON.stringify({ reason: "compiler-artifact", executable: exe })}\n${JSON.stringify({ reason: "compiler-artifact", executable: null })}\n${JSON.stringify({ reason: "build-finished", success: true })}\n`;
const sink = { write: () => {} };

test("the build argv is the manifest's, rustright dropped; non-adapter, unknown and non-broker builds are refused", () => {
  assert.deepEqual(journeyBuildCommand(doc, "J-017"), REST);
  assert.throws(() => journeyBuildCommand(doc, "J-001"), /not an adapter journey/);
  assert.throws(() => journeyBuildCommand(doc, "J-002"), /declares no build argv/);
  assert.throws(() => journeyBuildCommand(doc, "J-003"), /must start with `rustright`/);
  assert.throws(() => journeyBuildCommand(doc, "J-999"), /not declared/);
});

test("listingExecutables needs a successful build-finished and at least one executable", () => {
  assert.deepEqual(listingExecutables(listingFor("/t/a")), ["/t/a"]);
  assert.throws(() => listingExecutables(`${JSON.stringify({ reason: "compiler-artifact", executable: "/t/a" })}\n`), /build-finished/);
  assert.throws(() => listingExecutables(`${JSON.stringify({ reason: "build-finished", success: false })}\n`), /build-finished/);
  assert.throws(() => listingExecutables(`${JSON.stringify({ reason: "build-finished", success: true })}\n`), /no executable/);
});

test("buildJourney spawns the argv without a shell, keeps the listing bytes, executables (mode kept) and meta", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-jb-"));
  try {
    const exe = path.join(dir, "release_macos-abc");
    writeFileSync(exe, "binary-bytes"); chmodSync(exe, 0o755);
    const target = path.join(dir, "target");
    const calls = [];
    const spawn = (program, argv, options) => { calls.push({ program, argv, options }); return { status: 0, stdout: Buffer.from(listingFor(exe)), stderr: Buffer.from("compiling\n") }; };
    const built = buildJourney({ id: "J-017", doc, appRoot: dir, targetDir: target, env: { A: "1" }, spawn, stderr: sink });
    assert.equal(calls.length, 1);
    assert.equal(calls[0].program, "cargo");
    assert.deepEqual(calls[0].argv, REST.slice(1));
    assert.equal(calls[0].options.cwd, dir); assert.equal(calls[0].options.windowsHide, true); assert.equal(calls[0].options.shell, undefined);
    const out = path.join(target, "journeys", "J-017");
    assert.equal(readFileSync(path.join(out, "listing.json"), "utf8"), listingFor(exe));
    assert.equal(readFileSync(path.join(out, "bin", "release_macos-abc"), "utf8"), "binary-bytes");
    if (process.platform !== "win32") assert.equal(statSync(path.join(out, "bin", "release_macos-abc")).mode & 0o777, 0o755);
    assert.deepEqual(JSON.parse(readFileSync(path.join(out, "meta.json"), "utf8")), { id: "J-017", command: REST });
    assert.deepEqual(built.executables, ["release_macos-abc"]);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("a failed or empty build is refused and a clashing executable name is ambiguous", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-jb-"));
  try {
    const run = (result) => () => buildJourney({ id: "J-017", doc, appRoot: dir, targetDir: path.join(dir, "t"), env: {}, spawn: () => result, stderr: sink });
    assert.throws(run({ status: 101, stdout: Buffer.from("") }), /exited 101/);
    assert.throws(run({ error: new Error("ENOENT") }), /did not start/);
    assert.throws(run({ status: 0, stdout: Buffer.from(`${JSON.stringify({ reason: "build-finished", success: true })}\n`) }), /no executable/);
    assert.throws(() => buildJourney({ id: "../x", doc, appRoot: dir, targetDir: dir, env: {} }), /not a plain id/);
    const a = path.join(dir, "a", "same"), b = path.join(dir, "b", "same");
    mkdirSync(path.dirname(a)); mkdirSync(path.dirname(b)); writeFileSync(a, "1"); writeFileSync(b, "2");
    const two = `${listingFor(a)}${JSON.stringify({ reason: "compiler-artifact", executable: b })}\n`;
    assert.throws(run({ status: 0, stdout: Buffer.from(two) }), /share the name same/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("main reads the manifest relative to cwd, needs CARGO_TARGET_DIR and --id", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-jb-"));
  try {
    const exe = path.join(dir, "bin1"); writeFileSync(exe, "x");
    writeFileSync(path.join(dir, "journeys.toml"), `[[journey]]\nid = "J-017"\nrunner = "adapter"\nadapter = "mac"\n\n[[adapter]]\nname = "mac"\nbuild = ${JSON.stringify(BUILD)}\n`);
    const lines = [];
    const spawn = () => ({ status: 0, stdout: Buffer.from(listingFor(exe)), stderr: Buffer.from("") });
    assert.throws(() => main(["--manifest", "journeys.toml", "--id", "J-017"], { env: {}, cwd: dir, spawn }), /CARGO_TARGET_DIR is not set/);
    main(["--manifest", "journeys.toml", "--id", "J-017"], { env: { CARGO_TARGET_DIR: "tgt" }, cwd: dir, spawn, out: (m) => lines.push(m) });
    assert.equal(readFileSync(path.join(dir, "tgt", "journeys", "J-017", "bin", "bin1"), "utf8"), "x");
    assert.match(lines[0], /J-017/);
    assert.throws(() => parseArgs(["--manifest", "m"]), /at least one --id/);
    assert.equal(parseArgs(["--id", "J-1"]).manifest, "journeys.toml", "the manifest defaults to journeys.toml in the step's folder");
    assert.throws(() => parseArgs(["--platform", "mac"]), /unknown argument: --platform/, "the gate names ids; there is no --platform mode");
    assert.throws(() => parseArgs(["--nope"]), /unknown argument/);
  } finally { rmSync(dir, { recursive: true, force: true }); }
});

test("QA selects each platform's release-critical journeys, the set the gate builds; none is refused", async () => {
  const { criticalJourneyIds, manifestPlatform } = await import("./qa-journeys-build.mjs");
  const doc = { journey: [
    { id: "J-016", platforms: ["windows"], release_critical: true },
    { id: "J-017", platforms: ["macos"], release_critical: true },
    { id: "J-010", platforms: ["macos"], release_critical: false },
    { id: "J-020", platforms: ["macos", "windows"], release_critical: true },
  ] };
  assert.deepEqual(criticalJourneyIds(doc, "mac"), ["J-017", "J-020"]);
  assert.deepEqual(criticalJourneyIds(doc, "win"), ["J-016", "J-020"]);
  assert.deepEqual(criticalJourneyIds(doc, "windows"), ["J-016", "J-020"]);
  assert.equal(manifestPlatform("ios"), null);
  assert.throws(() => criticalJourneyIds(doc, "linux"), /no release_critical journey for linux/);
  assert.throws(() => criticalJourneyIds(doc, "ios"), /not mac, win or linux/);
});
