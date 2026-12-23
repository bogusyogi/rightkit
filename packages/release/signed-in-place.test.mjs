// bogusyogi/rightkit#2302: a binary re-signed in place is admitted only with a valid signature by the product's signer.
// The verifier is the real one (sign-windows.mjs); only signtool's answer is faked, through the signing context's `run`.
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { assertSealedWindowsBinaries, assertSignedInPlace, assertWindowsRunSigned, rewrittenStoredBinaries, windowsSigningContext } from "./sign-windows.mjs";
import { restoreUnsignedApp, treeDigests } from "./unsigned-app.mjs";

const signedBy = (leaf) => ({ status: 0, stdout: [
  "Signing Certificate Chain:",
  "    Issued to: Microsoft Identity Verification Root",
  "    Issued by: Microsoft Identity Verification Root",
  "    Expires:   Sat Jan 01 00:00:00 2045",
  "    SHA1 hash: 0000000000000000000000000000000000000000",
  `        Issued to: ${leaf}`,
  "        Issued by: Microsoft Identity Verification Root",
  "        Expires:   Sat Jan 01 00:00:00 2027",
  "        SHA1 hash: 1111111111111111111111111111111111111111",
  "The signature is timestamped: Wed Dec 23 12:00:00 2026",
  "Successfully verified: file",
].join("\n"), stderr: "" });
const GOOD = signedBy("Damned Ventures LLC");
const UNSIGNED = { status: 1, stdout: "", stderr: "SignTool Error: No signature found.\n" };
const BROKEN = { status: 1, stdout: "", stderr: "SignTool Error: WinVerifyTrust returned error: 0x80096010\n" };

function fixture(t, names = ["tool.exe"]) {
  const dir = mkdtempSync(path.join(os.tmpdir(), "rk-in-place-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const signtool = path.join(dir, "signtool.exe");
  writeFileSync(signtool, "");
  const files = names.map((name) => { const file = path.join(dir, name); writeFileSync(file, name); return file; });
  return { dir, signtool, files };
}
// `answers` maps a file name to signtool's reply; anything not listed is correctly signed.
const context = (signtool, answers = {}, extra = {}) => windowsSigningContext({
  platform: "win32", processEnv: { SIGNTOOL_PATH: signtool }, userEnvReader: () => "", quiet: true,
  run: (_cmd, args) => answers[path.basename(args.at(-1))] ?? GOOD, ...extra,
});
const refusedWith = (code, file) => (error) => error.code === code && error.file === file && error.message.includes(file);

test("a correctly signed re-signed file passes", (t) => {
  const { signtool, files } = fixture(t);
  assert.deepEqual(assertSignedInPlace(files, { ctx: context(signtool) }).map((record) => record.file), files);
});

test("a re-signed file with the wrong signer is refused and the signer found is named", (t) => {
  const { signtool, files } = fixture(t);
  assert.throws(() => assertSignedInPlace(files, { ctx: context(signtool, { "tool.exe": signedBy("Someone Else") }) }),
    (error) => refusedWith("RK_SIGNED_IN_PLACE_WRONG_SIGNER", files[0])(error) && error.message.includes("Someone Else"));
});

test("a re-signed file with no signature is refused", (t) => {
  const { signtool, files } = fixture(t);
  assert.throws(() => assertSignedInPlace(files, { ctx: context(signtool, { "tool.exe": UNSIGNED }) }), refusedWith("RK_SIGNED_IN_PLACE_UNSIGNED", files[0]));
});

test("a re-signed file with an invalid signature is refused", (t) => {
  const { signtool, files } = fixture(t);
  const untimestamped = { ...GOOD, stdout: GOOD.stdout.replace(/^The signature is timestamped.*\n/m, "") };
  for (const answer of [BROKEN, untimestamped, { status: 0, stdout: "", stderr: "" }]) {
    assert.throws(() => assertSignedInPlace(files, { ctx: context(signtool, { "tool.exe": answer }) }), refusedWith("RK_SIGNED_IN_PLACE_INVALID", files[0]));
  }
});

test("one bad file among several stops the run and is named", (t) => {
  const { signtool, files } = fixture(t, ["a.exe", "b.dll", "c.exe"]);
  assert.throws(() => assertSignedInPlace(files, { ctx: context(signtool, { "b.dll": signedBy("Someone Else") }) }), refusedWith("RK_SIGNED_IN_PLACE_WRONG_SIGNER", files[1]));
});

test("a re-signed file that has disappeared is refused", (t) => {
  const { dir, signtool } = fixture(t);
  const gone = path.join(dir, "gone.exe");
  assert.throws(() => assertSignedInPlace([gone], { ctx: context(signtool) }), refusedWith("RK_SIGNED_IN_PLACE_MISSING", gone));
});

test("without a verifier the result is blocked, never a pass", (t) => {
  const { dir, signtool, files } = fixture(t);
  const contexts = [
    context(signtool, {}, { platform: "darwin" }),
    context(path.join(dir, "no-signtool.exe"), {}, { exists: (file) => files.includes(file) }),
    context(signtool, { "tool.exe": { status: null, error: new Error("spawn ENOENT") } }),
  ];
  for (const ctx of contexts) assert.throws(() => assertSignedInPlace(files, { ctx }), refusedWith("RK_SIGNED_IN_PLACE_BLOCKED", files[0]));
});

test("every stored binary rewritten after restore is checked, and only those", (t) => {
  const { dir, signtool } = fixture(t, []);
  const workDir = path.join(dir, "work");
  const stored = { "payload/tool.exe": "tool", "payload/sub/lib.dll": "lib", "payload/vendor.dll": "vendor", "payload/notes.json": "{}", "side.exe": "side" };
  for (const [rel, text] of Object.entries(stored)) {
    const file = path.join(workDir, "app", rel);
    mkdirSync(path.dirname(file), { recursive: true });
    writeFileSync(file, text);
  }
  const expected = treeDigests(path.join(workDir, "app"));
  const payload = [{ role: "staging", store: "payload", restoreTo: "stage" }, { role: "sidecar", store: "side.exe", restoreTo: "bin/side-x86_64.exe" }];
  const resolve = (declared) => path.join(dir, "checkout", declared);
  restoreUnsignedApp({ workDir, document: { payload }, expected, resolve });
  assert.deepEqual(rewrittenStoredBinaries({ payload, expected, resolve }), []);
  for (const rel of ["stage/tool.exe", "stage/sub/lib.dll", "stage/notes.json", "bin/side-x86_64.exe"]) writeFileSync(resolve(rel), "rewritten");
  const changed = rewrittenStoredBinaries({ payload, expected, resolve });
  assert.deepEqual(changed.toSorted(), ["bin/side-x86_64.exe", "stage/sub/lib.dll", "stage/tool.exe"].map(resolve).toSorted());
  assert.throws(() => assertSignedInPlace(changed, { ctx: context(signtool, { "lib.dll": UNSIGNED }) }), refusedWith("RK_SIGNED_IN_PLACE_UNSIGNED", resolve("stage/sub/lib.dll")));
});

const verifierWith = (ctx) => (files) => assertSignedInPlace(files, { ctx });

test("the worker's check stops a Windows run on a wrong signer, for a signed file and for a rewritten stored one", (t) => {
  const { dir, signtool, files } = fixture(t, ["setup.exe", "stored.dll"]);
  const [signedFile, storedFile] = files;
  const verify = verifierWith(context(signtool, { "setup.exe": signedBy("Someone Else") }));
  assert.throws(() => assertWindowsRunSigned({ platform: "win", signed: new Set([signedFile]), storedInput: null, verify }), refusedWith("RK_SIGNED_IN_PLACE_WRONG_SIGNER", signedFile));
  const storedInput = { document: { payload: [{ store: "stored.dll", restoreTo: "stored.dll" }] }, receipt: { expected: { "stored.dll": "0".repeat(64) } } };
  const run = { platform: "win", signed: new Set(), storedInput, resolve: (declared) => path.join(dir, declared), verify: verifierWith(context(signtool, { "stored.dll": signedBy("Someone Else") })) };
  assert.throws(() => assertWindowsRunSigned(run), refusedWith("RK_SIGNED_IN_PLACE_WRONG_SIGNER", storedFile));
  assert.deepEqual(assertWindowsRunSigned({ ...run, platform: "mac" }), []);
});

test("the seal's check stops on a sealed Windows binary with a wrong signer and ignores files that carry no Authenticode signature", (t) => {
  const { signtool, files } = fixture(t, ["setup.exe", "setup.exe.sig"]);
  const verify = verifierWith(context(signtool, { "setup.exe": signedBy("Someone Else"), "setup.exe.sig": UNSIGNED }));
  assert.throws(() => assertSealedWindowsBinaries({ platform: "win", files, verify }), refusedWith("RK_SIGNED_IN_PLACE_WRONG_SIGNER", files[0]));
  assert.deepEqual(assertSealedWindowsBinaries({ platform: "win", files: [files[1]], verify }), []);
  assert.deepEqual(assertSealedWindowsBinaries({ platform: "mac", files, verify }), []);
});

// The two release scripts run at top level and cannot be run here without a Windows signer, so where they call the checks is read from their text.
test("the worker checks before its upload routes and the seal checks before it publishes the sealed folder", () => {
  const read = (file) => readFileSync(new URL(file, import.meta.url), "utf8");
  const at = (text, pattern) => { const found = pattern.exec(text); assert.ok(found, String(pattern)); return found.index; };
  const worker = read("./release.mjs");
  const call = at(worker, /^try \{\n {2}assertWindowsRunSigned\(\{ platform: opts\.platform, dryRun: opts\.dryRun, signed: signedInPlace, storedInput,[^\n]*\n\} catch \(error\) \{ fail\(error\.message\); \}$/m);
  assert.ok(call > at(worker, /^if \(!hardened && [^\n]*await runHardening\(\);$/m), "after the last signing and hardening step");
  assert.ok(call < at(worker, /^if \(opts\.upload && target\.publish\) \{$/m), "before the upload routes");
  const seal = read("./build-release.mjs");
  const check = at(seal, /^ {2}try \{\n {4}assertSealedWindowsBinaries\(\{ platform, files: files\.map\(\(file\) => path\.join\(temp, file\.name\)\) \}\);\n {2}\} catch \(error\) \{ fail\(error\.message\); \}$/m);
  assert.ok(check > at(seal, /copyFileSync\(source, path\.join\(temp, name\)\);/), "on the sealed copies");
  assert.ok(check < at(seal, /renameSync\(temp, sealedDir\);/), "before the sealed folder exists");
});
