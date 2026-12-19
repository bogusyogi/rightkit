import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { buildJourneyInput, copyRootsOf, gateStored, verifyBuildCopy, journeyIdsOf, mergeJourneyInputs, prepareJourneyInput, PREBUILT_SCHEMA, storedJourney } from "./qa-journeys-prebuilt.mjs";

const sha = (value) => createHash("sha256").update(value).digest("hex");
const COMMIT = "a".repeat(40);
const KEY = "0123456789abcdef0123456789abcdef";
const COMMAND = ["cargo", "test", "--no-run", "--message-format=json"];

// A stored gate step on disk, shaped as `gate stored` prints it: { folder, sha256: { rel: digest } }.
function fixture({ ids = ["J-017"], tamper = null } = {}) {
  const root = mkdtempSync(path.join(os.tmpdir(), "rk-jp-"));
  const folder = path.join(root, "artifacts", KEY);
  const sums = {};
  const put = (rel, bytes) => { const file = path.join(folder, ...rel.split("/")); mkdirSync(path.dirname(file), { recursive: true }); writeFileSync(file, bytes); sums[rel] = sha(bytes); };
  for (const id of ids) {
    const exe = `/gate/target/debug/deps/${id}-abc123`;
    put(`journeys/${id}/bin/${path.basename(exe)}`, `bytes-of-${id}`);
    put(`journeys/${id}/listing.json`, `${JSON.stringify({ reason: "compiler-artifact", package_id: "p", executable: exe, target: { name: id } })}\n${JSON.stringify({ reason: "build-finished", success: true })}\n`);
    put(`journeys/${id}/meta.json`, JSON.stringify({ id, command: COMMAND }));
  }
  if (tamper) tamper({ folder, sums, put });
  const stored = { commit: COMMIT, to: "build", class_a: "pass", build_digest: "b".repeat(64), tests_status: "pass", workspaces: { ws: { not_stored: [], stored: [{ step: "journeys", class: "build", folder, sha256: sums }] } } };
  return { root, folder, stored };
}
const ask = (f, over = {}) => buildJourneyInput({ stored: f.stored, commit: COMMIT, workspace: "ws", id: "J-017", ...over });

test("one journey: the listing points at the stored bin copy and the attestation binds listing, command and outputs", () => {
  const f = fixture();
  try {
    const { listing, attestation } = ask(f);
    const exe = path.join(f.folder, "journeys", "J-017", "bin", "J-017-abc123");
    assert.equal(JSON.parse(listing.split("\n")[0]).executable, exe);
    assert.equal(attestation.schema, PREBUILT_SCHEMA);
    assert.equal(attestation.request_id, KEY);
    assert.equal(attestation.request_sha256, "b".repeat(64));
    assert.equal(attestation.listing_sha256, sha(Buffer.from(listing)));
    assert.deepEqual(attestation.command, COMMAND);
    assert.deepEqual(attestation.outputs, [{ path: exe, sha256: sha("bytes-of-J-017") }]);
  } finally { rmSync(f.root, { recursive: true, force: true }); }
});

test("refusals: Class A not pass, another commit, another stage, unstored steps, no holder, bad request id", () => {
  const f = fixture();
  try {
    const stored = (s, over = {}) => () => storedJourney(s, { commit: COMMIT, workspace: "ws", id: "J-017", ...over });
    const step = f.stored.workspaces.ws.stored[0];
    assert.throws(stored({ ...f.stored, class_a: "none" }), /Class A .* not pass/);
    assert.throws(stored({ ...f.stored, commit: "c".repeat(40) }), /same commit/);
    assert.throws(stored({ ...f.stored, to: "check" }), /not build/);
    assert.throws(stored({ ...f.stored, build_digest: "x" }), /build_digest/);
    assert.throws(stored(f.stored, { workspace: "other" }), /no workspace/);
    assert.throws(stored({ ...f.stored, workspaces: { ws: { not_stored: ["build"], stored: [step] } } }), /not stored/);
    assert.throws(stored(f.stored, { id: "J-016" }), /keep journeys\/J-016\/listing.json/);
    assert.throws(stored({ ...f.stored, workspaces: { ws: { not_stored: [], stored: [{ ...step, folder: path.join(f.root, "artifacts", "NOT-HEX!") }] } } }), /request id/);
    assert.throws(stored({ ...f.stored, workspaces: { ws: { not_stored: [], stored: [{ ...step, folder: "relative/dir" }] } } }), /absolute/);
    assert.throws(stored(f.stored, { id: "../x" }), /plain id/);
  } finally { rmSync(f.root, { recursive: true, force: true }); }
});

test("a file changed after the gate stored it, a missing sum or a wrong listing sum is refused", () => {
  const f = fixture();
  try {
    writeFileSync(path.join(f.folder, "journeys", "J-017", "bin", "J-017-abc123"), "changed");
    assert.throws(() => ask(f), /on disk but the gate stored/);
  } finally { rmSync(f.root, { recursive: true, force: true }); }
  const g = fixture({ tamper: ({ sums }) => { delete sums["journeys/J-017/bin/J-017-abc123"]; } });
  try { assert.throws(() => ask(g), /holds no sha256 for journeys\/J-017\/bin/); } finally { rmSync(g.root, { recursive: true, force: true }); }
  const h = fixture({ tamper: ({ sums }) => { sums["journeys/J-017/listing.json"] = "0".repeat(64); } });
  try { assert.throws(() => ask(h), /listing.json is/); } finally { rmSync(h.root, { recursive: true, force: true }); }
});

test("several ids merge into one listing and one attestation; different commands or steps are refused", () => {
  const f = fixture({ ids: ["J-016", "J-017"] });
  try {
    const parts = ["J-016", "J-017"].map((id) => ask(f, { id }));
    const merged = mergeJourneyInputs(parts);
    const lines = merged.listing.trim().split("\n");
    assert.equal(lines.length, 3);
    assert.equal(lines.at(-1), JSON.stringify({ reason: "build-finished", success: true }));
    assert.equal(merged.attestation.outputs.length, 2);
    assert.equal(merged.attestation.listing_sha256, sha(Buffer.from(merged.listing)));
    const other = { ...parts[1], attestation: { ...parts[1].attestation, command: ["cargo", "build"] } };
    assert.throws(() => mergeJourneyInputs([parts[0], other]), /different build commands/);
    const elsewhere = { ...parts[1], attestation: { ...parts[1].attestation, request_id: "deadbeef" } };
    assert.throws(() => mergeJourneyInputs([parts[0], elsewhere]), /different gate build steps/);
    assert.throws(() => mergeJourneyInputs([]), /no journey/);
  } finally { rmSync(f.root, { recursive: true, force: true }); }
});

test("prepareJourneyInput asks the gate (injected spawn) and writes the listing and attestation files", () => {
  const f = fixture();
  const out = path.join(f.root, "out");
  try {
    const calls = [];
    const spawn = (bin, argv, options) => { calls.push({ bin, argv, options }); return { status: 0, stdout: JSON.stringify(f.stored), stderr: "" }; };
    const base = { repoRoot: "/repo", commit: COMMIT, workspace: "ws", ids: ["J-017"], gateBin: "/bin/gate", outDir: out, spawn };
    const result = prepareJourneyInput(base);
    assert.deepEqual(calls[0].argv, ["stored", "/repo", "--commit", COMMIT, "--to", "build", "--workspace", "ws"]);
    assert.equal(calls[0].options.windowsHide, true);
    const attestation = JSON.parse(readFileSync(result.attestation, "utf8"));
    assert.equal(attestation.listing_sha256, sha(readFileSync(result.listing)));
    assert.equal(attestation.request_id, KEY);
    assert.throws(() => prepareJourneyInput({ ...base, ids: [] }), /no journey id/);
    assert.throws(() => prepareJourneyInput({ ...base, commit: "abc" }), /full sha/);
    assert.throws(() => prepareJourneyInput({ ...base, gateBin: "" }), /no gate binary/);
    assert.throws(() => gateStored({ gateBin: "g", repoRoot: "/r", commit: COMMIT, workspace: "ws", spawn: () => ({ status: 2, stdout: "", stderr: "no" }) }), /printed no JSON/);
    assert.throws(() => gateStored({ gateBin: "g", repoRoot: "/r", commit: COMMIT, workspace: "ws", spawn: () => ({ error: new Error("boom") }) }), /did not start/);
  } finally { rmSync(f.root, { recursive: true, force: true }); }
});

test("journeyIdsOf reads --id and --id=", () => {
  assert.deepEqual(journeyIdsOf(["--id", "J-017", "--id=J-016", "--other"]), ["J-017", "J-016"]);
});

test("qa.journeys.prebuilt is validated and the QA command passes the produced input to `journeys run`", async () => {
  const { loadQaFloor, validateAppQaConfig } = await import("./release-qa-receipt.mjs");
  const { floor } = loadQaFloor();
  const qa = (journeys) => ({ version: "1", config: "rightkit-qa.toml", journeys, checks: { "smoke.launch": ["app.launch"] } });
  assert.deepEqual(validateAppQaConfig(qa({ prebuilt: { workspace: "ws" } }), floor, "installed"), []);
  assert.match(validateAppQaConfig(qa({ prebuilt: { workspace: "" } }), floor, "installed").join("\n"), /qa.journeys.prebuilt must be/);
  assert.match(validateAppQaConfig(qa({ prebuilt: { workspace: "ws", extra: 1 } }), floor, "installed").join("\n"), /qa.journeys.prebuilt must be/);
  assert.match(validateAppQaConfig(qa({ prebuilt: { workspace: "ws" }, receipt: "r.json" }), floor, "installed").join("\n"), /cannot be combined/);
  const src = readFileSync(new URL("./release-qa-command.mjs", import.meta.url), "utf8");
  assert.match(src, /journeysArgs\.push\("--from-cargo-json", input\.listing, "--prebuilt-attestation", input\.attestation\)/);
  assert.ok(src.indexOf("prepareJourneyInput)(") < src.indexOf("execJourneys(runnerFile"), "the input is produced before `journeys run`");
  const derive = src.indexOf("criticalJourneyIds(loadTomlParse()");
  assert.ok(derive > 0 && derive < src.indexOf("execJourneys(runnerFile"), "with no --id, QA derives the release-critical ids from the manifest before the run");
  assert.ok(!/qa\.journeys needs prebuilt/.test(src), "qa.journeys alone is enough: no prebuilt workspace is required");
});
test("the build copy is checked again after `journeys run` and before any receipt is read or sealed", () => {
  const src = readFileSync(new URL("./release-qa-command.mjs", import.meta.url), "utf8");
  const run = src.indexOf("journeysRun = execJourneys(runnerFile");
  const recheck = src.indexOf("if (journeysBuildCopy) verifyBuildCopy(");
  assert.ok(run > 0 && recheck > run, "the recheck follows the journeys run");
  assert.ok(!/\bcatch\b/.test(src.slice(run, recheck)), "no catch between the run and the recheck can swallow its refusal");
  const call = src.slice(recheck, src.indexOf("\n", recheck));
  assert.match(call, /listing: journeysBuildCopy\.listing, repoRoot, commit: source\.commit, appSubpath: journeysBuildCopy\.appSubpath, guard: journeysBuildCopy\.guard/, "the recheck reads the listing captured before the run, at the sealed commit");
  assert.ok(recheck < src.indexOf("journeysReceiptFromOutput(journeysRun?.stdout)"), "the recheck runs before the receipt is located");
  assert.ok(recheck < src.indexOf("validateJourneysReceipt({ runnerFile"), "the recheck runs before the receipt is validated");
  assert.ok(recheck < src.indexOf("sealQaReceipt(buildQaReceipt("), "the recheck runs before anything is sealed");
});
test("a gate build that moves the copy during the journeys run fails the recheck with the same refusal as the prepare check", () => {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-jr-"));
  try {
    const listingFile = path.join(dir, "listing.json");
    const listing = `${JSON.stringify({ reason: "compiler-artifact", executable: "/gate/x", manifest_path: "/gate/src/app/qa-e2e/Cargo.toml" })}\n`;
    writeFileSync(listingFile, listing);
    const blobs = { "app/rightkit-qa.toml": "a=1\n", "app/package.json": "{}", "app/qa-e2e/helpers/h.ps1": "h" };
    const spawn = (_bin, argv) => {
      if (argv[0] === "ls-tree") { const rel = argv.at(-1); return { status: 0, stdout: Buffer.from(Object.keys(blobs).filter((n) => n === rel || n.startsWith(`${rel}/`)).map((n) => `${n}\0`).join("")) }; }
      return { status: 0, stdout: Buffer.from(blobs[argv[2].split(":")[1]]) };
    };
    const copy = { "/gate/src/app/rightkit-qa.toml": "a=1\n", "/gate/src/app/package.json": "{}", "/gate/src/app/qa-e2e/helpers/h.ps1": "h" };
    const readFile = (file) => { const v = copy[file.split(path.sep).join("/")]; if (v === undefined) throw new Error("ENOENT"); return Buffer.from(v); };
    const check = () => verifyBuildCopy({ listing: readFileSync(listingFile, "utf8"), repoRoot: "/repo", commit: COMMIT, appSubpath: "app", spawn, readFile });
    assert.equal(check().checked, 3, "before the run the copy matches the sealed commit");
    copy["/gate/src/app/qa-e2e/helpers/h.ps1"] = "moved to another commit during the run";
    assert.throws(check, /build copy at \/gate\/src\/app holds a different qa-e2e\/helpers\/h\.ps1/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("the build copy the run reads must still equal the sealed commit: a moved copy is refused, matching files pass", () => {
  const listing = `${JSON.stringify({ reason: "compiler-artifact", executable: "/gate/x", manifest_path: "/gate/src/app/qa-e2e/Cargo.toml" })}\n`;
  assert.deepEqual(copyRootsOf(listing), ["/gate/src/app"]);
  const blobs = { "app/rightkit-qa.toml": "a=1\r\n", "app/package.json": "{}", "app/qa-e2e/helpers/h.ps1": "h" };
  const spawn = (bin, argv) => {
    assert.equal(bin, "git");
    if (argv[0] === "ls-tree") { const rel = argv.at(-1); return { status: 0, stdout: Buffer.from(Object.keys(blobs).filter((n) => n === rel || n.startsWith(`${rel}/`)).map((n) => `${n}\0`).join("")) }; }
    return { status: 0, stdout: Buffer.from(blobs[argv[2].split(":")[1]]) };
  };
  const copy = { "/gate/src/app/rightkit-qa.toml": "a=1\n", "/gate/src/app/package.json": "{}", "/gate/src/app/qa-e2e/helpers/h.ps1": "h" };
  const readFile = (file) => { const v = copy[file.split(path.sep).join("/")]; if (v === undefined) throw new Error("ENOENT"); return Buffer.from(v); };
  const base = { listing, repoRoot: "/repo", commit: COMMIT, appSubpath: "app", spawn, readFile };
  assert.equal(verifyBuildCopy(base).checked, 3, "the crate folder (its helpers) is guarded without being named");
  copy["/gate/src/app/qa-e2e/helpers/h.ps1"] = "other commit";
  assert.throws(() => verifyBuildCopy(base), /different qa-e2e\/helpers\/h\.ps1/);
  delete copy["/gate/src/app/qa-e2e/helpers/h.ps1"];
  assert.throws(() => verifyBuildCopy(base), /no longer holds qa-e2e\/helpers\/h\.ps1/);
  copy["/gate/src/app/qa-e2e/helpers/h.ps1"] = "h";
  assert.throws(() => verifyBuildCopy({ ...base, guard: ["helpers"] }), /guard entry helpers matches no file/, "a guard that matches nothing is refused, never skipped");
  assert.throws(() => verifyBuildCopy({ ...base, listing: "{}\n" }), /cannot be located/);
  assert.throws(() => verifyBuildCopy({ ...base, spawn: () => ({ status: 1, stderr: "bad" }) }), /git ls-tree failed/);
});

test("with no workspace named, QA finds the one gate workspace that kept the journey; none or two is refused", () => {
  const sums = { "journeys/J-017/listing.json": "a".repeat(64) };
  const step = { folder: "/gate/out/0123456789abcdef", sha256: sums };
  const base = { class_a: "pass", commit: COMMIT, to: "build", build_digest: "b".repeat(64) };
  const one = { ...base, workspaces: { app: { stored: [] }, "app-qa-e2e": { stored: [step] } } };
  assert.equal(storedJourney(one, { commit: COMMIT, id: "J-017" }).folder, step.folder);
  assert.throws(() => storedJourney({ ...base, workspaces: { app: { stored: [] } } }, { commit: COMMIT, id: "J-017" }), /0 gate workspaces keep journeys\/J-017/);
  assert.throws(() => storedJourney({ ...base, workspaces: { a: { stored: [step] }, b: { stored: [step] } } }, { commit: COMMIT, id: "J-017" }), /2 gate workspaces keep/);
  const argv = [];
  gateStored({ gateBin: "/g", repoRoot: "/r", commit: COMMIT, workspace: null, spawn: (_bin, args) => { argv.push(...args); return { status: 0, stdout: "{}" }; } });
  assert.ok(!argv.includes("--workspace"), "no workspace is named to the gate when none is configured");
});
