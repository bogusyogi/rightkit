import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { appendFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { notarizeAppBundle, notarizeMacosArtifact, stapleMacosArtifact, validateNotarizationReceipt, STAPLING_SKIPPED_PORTABLE } from "./macos-notarization.mjs";
import { spawnSync } from "./background-process.mjs";

function fixture(t, extension = ".dmg") {
  const root = mkdtempSync(path.join(os.tmpdir(), "right-notary-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const archive = path.join(root, `MailRight_0.2.131_universal${extension}`);
  writeFileSync(archive, "signed artifact");
  return { archive, receiptPath: path.join(root, "state", "macos-notarization.json"), authArgs: [] };
}
function mockXcrun({ accepted = true, alreadyStapled = false, failStaple = false, failValidation = false, mutate = false, stapleThenFail = false } = {}) {
  const calls = [];
  let stapled = alreadyStapled;
  const run = (cmd, args) => {
    if (cmd === "/bin/launchctl") return { status: 0, stdout: "Aqua" };
    if (cmd === "/usr/bin/security") return { status: 0 };
    calls.push([cmd, ...args]);
    if (args[0] === "notarytool") return { status: 0, stdout: JSON.stringify({ status: accepted ? "Accepted" : "Invalid", id: "submission" }) };
    if (args[1] === "staple") {
      if (failStaple) return { status: 1, stderr: "no ticket" };
      if (stapleThenFail) {
        // the stapler changes the file and attaches the ticket, then stops with an error
        stapled = true;
        appendFileSync(args[2], "partial staple");
        return { status: 1, stderr: "interrupted" };
      }
      stapled = true;
      if (mutate && !args[2].endsWith(".app")) appendFileSync(args[2], "ticket");
      return { status: 0, stdout: "stapled" };
    }
    return { status: stapled && !failValidation ? 0 : 65, stderr: "missing or invalid ticket" };
  };
  return { calls, run };
}

test("Accepted DMG is stapled & validated before receipt hashes final bytes", (t) => {
  const files = fixture(t);
  const mock = mockXcrun({ mutate: true });
  const receipt = notarizeMacosArtifact({ ...files, env: {}, run: mock.run });
  assert.deepEqual(mock.calls.map((call) => call.slice(1, 3)), [["stapler", "validate"], ["notarytool", "submit"], ["stapler", "validate"], ["stapler", "staple"], ["stapler", "validate"]]);
  assert.equal(receipt.archive.sha256, createHash("sha256").update(readFileSync(files.archive)).digest("hex"));
  assert.equal(receipt.stapling[0].validated, true);
  assert.doesNotThrow(() => validateNotarizationReceipt({ ...files, run: mock.run }));
  assert.equal(mock.calls.at(-1)[2], "validate");
});

test("already stapled artifact skips staple & asserts validation", (t) => {
  const files = fixture(t);
  const mock = mockXcrun({ alreadyStapled: true });
  const result = stapleMacosArtifact(files.archive, { env: {}, run: mock.run });
  assert.equal(result.alreadyStapled, true);
  assert.deepEqual(mock.calls.map((call) => call[2]), ["validate", "validate"]);
});

for (const options of [{ accepted: false }, { failStaple: true }, { failValidation: true }]) {
  test(`notarization failure ${JSON.stringify(options)} never writes sealable receipt`, (t) => {
    const files = fixture(t);
    const mock = mockXcrun(options);
    assert.throws(() => notarizeMacosArtifact({ ...files, env: {}, run: mock.run }), /not accepted|staple.*failed|validate.*failed/);
    assert.equal(existsSync(files.receiptPath), false);
    if (options.accepted === false) assert.equal(mock.calls.filter((call) => call[1] === "notarytool").length, 1);
  });
}

test("separately notarized app ZIP staples app bundle, never ZIP", (t) => {
  const files = fixture(t, ".zip");
  const app = path.join(path.dirname(files.archive), "MailRight.app");
  mkdirSync(app);
  const mock = mockXcrun();
  const receipt = notarizeMacosArtifact({ ...files, app, env: {}, run: mock.run });
  assert.deepEqual(receipt.stapling.map((item) => item.file), [app]);
  assert.ok(mock.calls.filter((call) => call[1] === "stapler").every((call) => call[3] === app));
  assert.doesNotThrow(() => validateNotarizationReceipt({ ...files, run: mock.run }));
});

test("ZIP without app path fails before submission", (t) => {
  const files = fixture(t, ".zip");
  const mock = mockXcrun();
  assert.throws(() => notarizeMacosArtifact({ ...files, run: mock.run }), /require notarize.app/);
  assert.equal(mock.calls.length, 0);
});

test("pre-seal validation rejects missing staple, altered archive & invalid final ticket", (t) => {
  const files = fixture(t);
  const mock = mockXcrun();
  const receipt = notarizeMacosArtifact({ ...files, env: {}, run: mock.run });
  assert.throws(() => validateNotarizationReceipt({ ...files, run: mockXcrun().run }), /validate failed/);
  writeFileSync(files.receiptPath, JSON.stringify({ ...receipt, stapling: [] }));
  assert.throws(() => validateNotarizationReceipt({ ...files, run: mock.run }), /missing macOS stapling evidence/);
  writeFileSync(files.receiptPath, JSON.stringify(receipt));
  appendFileSync(files.archive, "different");
  assert.throws(() => validateNotarizationReceipt({ ...files, run: mock.run }), /invalid macOS notarization receipt/);
});

test("app is notarized and stapled as its own ticket before DMG packaging; DMG still gets its own", (t) => {
  const root = mkdtempSync(path.join(os.tmpdir(), "right-notary-app-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const app = path.join(root, "Slice.app");
  mkdirSync(path.join(app, "Contents"), { recursive: true });
  const dmg = path.join(root, "Slice.dmg"); writeFileSync(dmg, "dmg");
  const mock = mockXcrun();
  const order = [];
  const run = (cmd, args, options) => {
    if (cmd === "/usr/bin/ditto") { order.push("ditto"); writeFileSync(args.at(-1), "zip"); return { status: 0 }; }
    return mock.run(cmd, args, options);
  };
  const appReceipt = notarizeAppBundle({ app, receiptPath: path.join(root, "app.json"), authArgs: [], env: {}, run });
  assert.equal(appReceipt.archive.file, `${app}.zip`);
  assert.deepEqual(appReceipt.stapling.map((item) => item.file), [app]);
  assert.ok(appReceipt.stapling.every((item) => item.validated));
  assert.deepEqual(mock.calls.map((call) => call.slice(1, 3)), [["notarytool", "submit"], ["stapler", "validate"], ["stapler", "staple"], ["stapler", "validate"]]);
  assert.doesNotThrow(() => validateNotarizationReceipt({ receiptPath: path.join(root, "app.json"), archive: `${app}.zip`, run }));
  // The DMG is then notarized without --app (the packaged app already carries its ticket).
  const dmgReceipt = notarizeMacosArtifact({ archive: dmg, receiptPath: path.join(root, "dmg.json"), authArgs: [], env: {}, run });
  assert.deepEqual(dmgReceipt.stapling.map((item) => item.file), [dmg]);
  assert.equal(order[0], "ditto");
});

test("app notarization refuses a non-.app path and surfaces ditto failure", () => {
  assert.throws(() => notarizeAppBundle({ app: "/tmp/Slice.dmg", receiptPath: "/tmp/x.json", run: () => ({ status: 0 }) }), /must name an app bundle/);
  assert.throws(() => notarizeAppBundle({ app: "/tmp/Slice.app", receiptPath: "/tmp/x.json", run: () => ({ status: 1, stderr: "boom" }) }), /ditto failed: boom/);
});

test("staple: false notarizes an archive of bare executables without stapling and the receipt validates", (t) => {
  const files = fixture(t, ".zip");
  const mock = mockXcrun();
  const receipt = notarizeMacosArtifact({ ...files, staple: false, env: {}, run: mock.run });
  assert.deepEqual(mock.calls.map((call) => call.slice(1, 3)), [["notarytool", "submit"]]);
  assert.deepEqual(receipt.stapling, []);
  assert.equal(receipt.staplingSkipped, STAPLING_SKIPPED_PORTABLE);
  assert.equal(validateNotarizationReceipt({ receiptPath: files.receiptPath, archive: files.archive, run: mock.run }).notarization.status, "Accepted");
  assert.deepEqual(mock.calls.map((call) => call.slice(1, 3)), [["notarytool", "submit"]], "validation runs no stapler on a skipped receipt");
});

test("staple: false is refused for a DMG archive or with notarize.app, and a bare receipt without the marker is rejected", (t) => {
  const dmg = fixture(t);
  assert.throws(() => notarizeMacosArtifact({ ...dmg, staple: false, run: mockXcrun().run }), /only to archives of bare executables/);
  const zip = fixture(t, ".zip");
  const app = path.join(path.dirname(zip.archive), "App.app");
  mkdirSync(app);
  assert.throws(() => notarizeMacosArtifact({ ...zip, staple: false, app, run: mockXcrun().run }), /only to archives of bare executables/);
  const sha256 = createHash("sha256").update(readFileSync(zip.archive)).digest("hex");
  mkdirSync(path.dirname(zip.receiptPath), { recursive: true });
  writeFileSync(zip.receiptPath, JSON.stringify({ schema: 1, signingContract: "macos-developer-id-notarized-portable-v1", archive: { file: zip.archive, sha256, sizeBytes: 15 }, notarization: { status: "Accepted", id: "x" }, stapling: [] }));
  assert.throws(() => validateNotarizationReceipt({ receiptPath: zip.receiptPath, archive: zip.archive, run: mockXcrun().run }), /missing macOS stapling evidence/);
});

test("P190: every xcrun child of a notarization gets a deadline", (t) => {
  const files = fixture(t);
  const mock = mockXcrun();
  const seen = [];
  const run = (cmd, args, options) => {
    if (cmd === "xcrun") seen.push({ args, timeout: options?.timeout });
    return mock.run(cmd, args, options);
  };
  notarizeMacosArtifact({ ...files, env: {}, run });
  assert.ok(seen.length >= 3, "expected submit, staple and validate calls");
  for (const call of seen) assert.ok(Number.isFinite(call.timeout) && call.timeout > 0, `${call.args.slice(0, 2).join(" ")} has no deadline`);
});

test("P191: a failed xcrun with empty stderr reports its stdout, not a blank message", (t) => {
  if (process.platform === "win32") t.skip("the stand-in xcrun is a POSIX shell script");
  const files = fixture(t);
  const dir = mkdtempSync(path.join(os.tmpdir(), "right-fake-xcrun-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  writeFileSync(path.join(dir, "xcrun"), "#!/bin/sh\nprintf 'Invalid'\nexit 1\n", { mode: 0o755 });
  const mock = mockXcrun();
  const run = (cmd, args, options) => cmd === "xcrun"
    ? spawnSync(cmd, args, { ...options, env: { ...process.env, PATH: `${dir}${path.delimiter}${process.env.PATH}` } })
    : mock.run(cmd, args, options);
  assert.throws(() => notarizeMacosArtifact({ ...files, env: {}, run }), /Invalid/);
});

function sha256(file) {
  return createHash("sha256").update(readFileSync(file)).digest("hex");
}

test("P192: an accepted submission is kept before stapling, and a rerun staples it without submitting again", (t) => {
  const files = fixture(t);
  const recordPath = `${files.receiptPath}.accepted.json`;
  const failing = mockXcrun({ failStaple: true });
  assert.throws(() => notarizeMacosArtifact({ ...files, env: {}, run: failing.run }), /staple.*failed/);
  const record = JSON.parse(readFileSync(recordPath, "utf8"));
  assert.deepEqual([record.status, record.id], ["Accepted", "submission"]);
  assert.ok(record.checksums.includes(sha256(files.archive)));
  const rerun = mockXcrun();
  const receipt = notarizeMacosArtifact({ ...files, env: {}, run: rerun.run });
  assert.equal(rerun.calls.filter((call) => call[1] === "notarytool").length, 0);
  assert.equal(receipt.notarization.id, "submission");
  assert.equal(receipt.stapling[0].validated, true);
  assert.equal(existsSync(recordPath), false);
});

test("P192: a stapler that changes the file and then stops is resumed without submitting again", (t) => {
  const files = fixture(t);
  const before = sha256(files.archive);
  const interrupted = mockXcrun({ stapleThenFail: true });
  assert.throws(() => notarizeMacosArtifact({ ...files, env: {}, run: interrupted.run }), /staple.*failed/);
  assert.notEqual(sha256(files.archive), before, "the stand-in stapler changed the file");
  const rerun = mockXcrun({ alreadyStapled: true });
  const receipt = notarizeMacosArtifact({ ...files, env: {}, run: rerun.run });
  assert.equal(rerun.calls.filter((call) => call[1] === "notarytool").length, 0, "a stapled file must not be submitted again");
  assert.equal(receipt.archive.sha256, sha256(files.archive));
});

test("P192: a stop after stapling, before the receipt, keeps the stapled checksum for the rerun", (t) => {
  const files = fixture(t);
  mkdirSync(files.receiptPath, { recursive: true });
  const first = mockXcrun({ mutate: true });
  assert.throws(() => notarizeMacosArtifact({ ...files, env: {}, run: first.run }));
  const record = JSON.parse(readFileSync(`${files.receiptPath}.accepted.json`, "utf8"));
  assert.ok(record.checksums.includes(sha256(files.archive)), "the stapled checksum must be kept");
  rmSync(files.receiptPath, { recursive: true, force: true });
  const rerun = mockXcrun({ alreadyStapled: true });
  const receipt = notarizeMacosArtifact({ ...files, env: {}, run: rerun.run });
  assert.equal(rerun.calls.filter((call) => call[1] === "notarytool").length, 0);
  assert.equal(receipt.notarization.id, "submission");
});

test("P192: a record never applies to a file whose checksum is neither the accepted nor the stapled one", (t) => {
  const files = fixture(t);
  const failing = mockXcrun({ failStaple: true });
  assert.throws(() => notarizeMacosArtifact({ ...files, env: {}, run: failing.run }), /staple.*failed/);
  writeFileSync(files.archive, "different bytes");
  const rerun = mockXcrun();
  notarizeMacosArtifact({ ...files, env: {}, run: rerun.run });
  assert.equal(rerun.calls.filter((call) => call[1] === "notarytool").length, 1, "a changed file must be submitted");
});
