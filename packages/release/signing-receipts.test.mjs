import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign as cryptoSign } from "node:crypto";
import * as fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { runInNewContext } from "node:vm";
import { signingReceiptPath } from "./signing-receipts.mjs";
import { platformDirOf } from "./platform-dir.mjs";
import { sealedArtifactRoutes } from "./desktop-routes.mjs";
import { assertSealedWindowsBinaries } from "./sign-windows.mjs";
import { producerFilesOf } from "./gate-release-admission.mjs";
import { notarizeMacosArtifact, validateNotarizationReceipt } from "./macos-notarization.mjs";
import { devtoolsEvidence, resolveDevtoolsAllowance } from "./devtools-policy.mjs";
import { assertUpdaterKeyId, assertUpdaterSignature, isSuiteUpdaterApp, resolveUpdaterTrust } from "./github-updater-release.mjs";

const source = fs.readFileSync(new URL("./build-release.mjs", import.meta.url), "utf8");
const hashFile = (file) => createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const hashFileText = (text) => createHash("sha256").update(text).digest("hex");

test("MailRight config seals current build receipts despite stale legacy & other-build receipts", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "right-seal-receipts-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const vaultRoot = path.join(root, ".right-release");
  const releaseId = "mailright-0.2.131-12345678";
  const stateRoot = path.join(vaultRoot, "state", releaseId, "mac");
  const configPath = path.join(root, "right-release.config.mjs");
  const dmg = "MailRight_0.2.131_universal.dmg";
  const target = {
    signed: true, signingContract: "macos-developer-id-notarized-portable-v1",
    prePackage: { cmd: "node", args: ["scripts/mac-dmg.mjs", "--prepare"] },
    sign: { prePackageFiles: [dmg] }, notarize: { file: dmg, profile: "apple-dev-notary" },
    package: { cmd: "node", args: ["scripts/mac-dmg.mjs", "--finalize"] },
    installer: { artifacts: [{ file: dmg, key: "mailright/installers/mac/current/MailRight_universal.dmg" }] },
    updater: { artifacts: [{ file: "MailRight.app.tar.gz", signature: "MailRight.app.tar.gz.sig", platform: "darwin-aarch64", key: "mailright/updates/mac/current/MailRight.app.tar.gz" }] },
  };
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const keyId = Buffer.from("0102030405060708", "hex");
  const updaterBytes = Buffer.from("real signed updater fixture");
  const signature = cryptoSign(null, updaterBytes, privateKey);
  const trustedComment = "receipt fixture";
  const signatureEnvelope = Buffer.from(`untrusted comment: fixture\n${Buffer.concat([Buffer.from("Ed"), keyId, signature]).toString("base64")}\ntrusted comment: ${trustedComment}\n${cryptoSign(null, Buffer.concat([signature, Buffer.from(trustedComment)]), privateKey).toString("base64")}\n`).toString("base64");
  const updaterPublicKey = Buffer.concat([Buffer.from("Ed"), keyId, publicKey.export({ type: "spki", format: "der" }).subarray(-32)]).toString("base64");
  // mailright is a suite app, so the seal takes its updater key from the contract; this fixture signs with a key of its own,
  // so the seal under test is handed a key list that holds that key (the fixture's key id is its bytes reversed).
  const fixtureKeyId = "0807060504030201";
  const fixtureKeys = [{ kid: fixtureKeyId, publicKey: updaterPublicKey, notAfter: null, notAfterUnix: null }];
  const config = { app: "mailright", version: "0.2.131", distribution: { updaterPublicKey, updaterKeyId: fixtureKeyId }, targets: { mac: target } };
  fs.writeFileSync(configPath, `export default ${JSON.stringify(config)}`);
  for (const file of [dmg, "MailRight.app.tar.gz", "MailRight.app.tar.gz.sig"]) fs.writeFileSync(path.join(root, file), file);
  fs.writeFileSync(path.join(root, "MailRight.app.tar.gz"), updaterBytes);
  fs.writeFileSync(path.join(root, "MailRight.app.tar.gz.sig"), signatureEnvelope);
  fs.mkdirSync(stateRoot, { recursive: true });
  fs.writeFileSync(path.join(stateRoot, "macos-signing.json"), JSON.stringify({ schema: 1, signingContract: target.signingContract, files: [{ file: path.join(root, dmg) }] }));
  const run = (cmd, args) => cmd === "/bin/launchctl" ? { status: 0, stdout: "Aqua" }
    : args[0] === "notarytool" ? { status: 0, stdout: JSON.stringify({ status: "Accepted", id: "current-build" }) } : { status: 0 };
  // env: {} so a host SSH session cannot route this through the live signing agent; `run` fakes the Aqua session.
  notarizeMacosArtifact({ archive: path.join(root, dmg), receiptPath: path.join(stateRoot, "macos-notarization.json"), authArgs: [], run, env: {} });
  for (const staleRoot of [path.join(vaultRoot, "receipts"), path.join(vaultRoot, "state", "mailright-0.2.130-deadbeef", "mac")]) {
    fs.mkdirSync(staleRoot, { recursive: true });
    for (const phase of ["signing", "notarization"]) fs.writeFileSync(path.join(staleRoot, `macos-${phase}.json`), "stale receipt");
  }
  // Execute production identity calculation & seal without invoking build/install/signing.
  const identityStart = source.indexOf("  const inputHashes = hashInputs(requiredInputs);");
  const identityEnd = source.indexOf("  const cargoLock =", identityStart);
  const signingIdentity = runInNewContext(`${source.slice(identityStart, identityEnd)}\nsigningIdentity;`, {
    config, target, configPath, platform: "mac", appRoot: root, vaultRoot, shortCommit: "12345678", process,
    requiredInputs: [], hashInputs: () => ({}), hashFile, hashFileText, path, MAC_PIPELINE_FINGERPRINT: "test", signingReceiptPath, platformDirOf, stateRoot,
  });
  assert.deepEqual(Array.from(signingIdentity.receiptInputs), [path.join(stateRoot, "macos-signing.json"), path.join(stateRoot, "macos-notarization.json")]);
  const sealStart = source.indexOf("function sealRelease(");
  const sealEnd = source.indexOf("\nfunction collectToolVersions", sealStart);
  const validations = [];
  const seal = runInNewContext(`${source.slice(sealStart, sealEnd)}\nsealRelease;`, {
    ...fs, path, process, platformDirOf, hashFile, devtoolsEvidence, resolveDevtoolsAllowance, assertUpdaterSignature, isSuiteUpdaterApp, producerFilesOf, sealedArtifactRoutes, assertSealedWindowsBinaries,
    // The fixture has no tauri.conf.json, so the trust the seal asks for is the contract key lookup, over the fixture's key list.
    desktopUpdaterTrust: ({ config: sealed }) => resolveUpdaterTrust({ app: sealed.app, configuredPublicKey: sealed.distribution.updaterPublicKey, configuredKeyId: sealed.distribution.updaterKeyId, keys: fixtureKeys }),
    assertUpdaterKeyId: (signature, keyId, label, options = {}) => assertUpdaterKeyId(signature, keyId, label, { ...options, keys: fixtureKeys }),
    writeJson: (file, value) => fs.writeFileSync(file, JSON.stringify(value)),
    fail: (message) => { throw new Error(message); },
    resolveArtifactDir: () => root, materializeArtifacts: () => {}, completeArtifactLease: () => {}, retainArtifacts: () => ({ removed: [] }),
    validateNotarizationReceipt: (args) => validateNotarizationReceipt({ ...args, run: (cmd, args) => { validations.push([cmd, ...args]); return run(cmd, args); } }),
  });
  const options = { configRoot: root, sealedDir: path.join(vaultRoot, "sealed", releaseId, "mac"), releaseId, config, target, platform: "mac", commit: "12345678".repeat(5), inputHashes: {}, toolVersions: {}, cacheKey: "test", signingIdentity, qaAdmission: { digest: "a".repeat(64), floorDigest: "b".repeat(64) } };
  seal(options);
  const manifest = JSON.parse(fs.readFileSync(path.join(options.sealedDir, "release-manifest.json"), "utf8"));
  assert.deepEqual(manifest.signing.receipts.map((item) => item.file), Array.from(signingIdentity.receiptInputs));
  assert.ok(manifest.signing.receipts.every((item) => item.sha256 === hashFile(item.file)));
  assert.deepEqual(validations, [["xcrun", "stapler", "validate", path.join(root, dmg)]]);
  fs.rmSync(path.join(stateRoot, "macos-notarization.json"));
  assert.throws(() => seal({ ...options, sealedDir: `${options.sealedDir}-missing` }), /missing current-build macOS/);
});

test("receipt overrides resolve relative to nested app root & defaults use build state", () => {
  const appRoot = path.resolve("fixture", "tauri-app-next");
  const stateRoot = path.resolve("fixture", ".right-release", "state", "same-build", "mac");
  const target = { sign: { receipt: "custom/sign.json", installerReceipt: "custom/installer.json" }, notarize: { receipt: "custom/notary.json" } };
  assert.equal(signingReceiptPath({ appRoot, stateRoot, target, platform: "mac", phase: "signing" }), path.join(appRoot, "custom/sign.json"));
  assert.equal(signingReceiptPath({ appRoot, stateRoot, target, platform: "mac", phase: "notarization" }), path.join(appRoot, "custom/notary.json"));
  assert.equal(signingReceiptPath({ appRoot, stateRoot, target, platform: "win", phase: "installer" }), path.join(appRoot, "custom/installer.json"));
  assert.equal(signingReceiptPath({ appRoot, stateRoot, target, platform: "win", phase: "embedding" }), path.join(stateRoot, "windows-embedding.json"));
});
