import assert from "node:assert/strict";
import { createHash, generateKeyPairSync, sign as cryptoSign } from "node:crypto";
import { writeFileSync } from "node:fs";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { fileURLToPath } from "node:url";
import test from "node:test";
import { unmanagedEnv } from "./test-support/unmanaged-env.mjs";
import { scratchHome, withoutCredentials } from "./test-support/scratch-env.mjs";
import { tempRoot } from "./test-support/temp-roots.mjs";
import { RIGHT_SUITE_LEGACY_HOSTS, RIGHT_SUITE_PUBLIC_INSTALLER_BASE, RIGHT_SUITE_UPDATER_SIGNING_KEY_ID } from "./suite-api.generated.mjs";
import { assertGitHubRepository, assertUpdaterKeyId, assertUpdaterPlatform, assertUpdaterSignature, buildLatestJson, githubAssetUrl, githubTag, resolveUpdaterTrust } from "./github-updater-release.mjs";
import { desktopRoutes, planR2Publication, sealedArtifactRoutes } from "./desktop-routes.mjs";
import { desktopPublisher } from "./desktop-publication.mjs";
import { desktopUpdaterTrust } from "./desktop-updater-trust.mjs";
import { readVerifiedArtifact } from "./publication-artifacts.mjs";

const publisher = fileURLToPath(new URL("./publish-update.mjs", import.meta.url));

// A Windows release as the publisher holds it after admission: real files, the producer's own routes and verified artifacts.
function sealedRelease({ installer = [], updater = [], distribution = { provider: "r2-rightapps" } }) {
  const dir = tempRoot("right-publish-test-");
  const config = { schema: 1, app: "fixture", version: "1.2.3", distribution, targets: { win: { installer: { artifacts: installer }, updater: { artifacts: updater } } } };
  const roles = new Map();
  const declare = (file, role) => roles.set(file, new Set([...(roles.get(file) ?? []), role]));
  for (const item of installer) declare(item.file, "installer");
  for (const item of updater) { declare(item.file, "updater"); declare(item.signature, "updater-signature"); }
  const artifacts = new Map();
  for (const name of roles.keys()) {
    const file = path.join(dir, name);
    const bytes = Buffer.from(`signed ${name}`);
    writeFileSync(file, bytes);
    artifacts.set(name, readVerifiedArtifact(file, { sha256: createHash("sha256").update(bytes).digest("hex") }));
  }
  const sourceNames = new Map([...roles.keys()].map((name) => [path.join(dir, name), name]));
  const manifest = {
    routes: sealedArtifactRoutes({ target: config.targets.win, config, sourceNames, resolveArtifactPath: (file) => path.join(dir, file) }),
    files: [...roles].map(([name, set]) => ({ name, role: [...set].join("+") })),
  };
  return { config, manifest, sealed: { manifest, artifacts } };
}

function plan(release, tier) {
  const { config, manifest, sealed } = release;
  const { routes } = desktopRoutes({ config, platform: "win", tier, manifest });
  return planR2Publication({ config, platform: "win", tier, sealed, routes, signatureFor: (item) => `signature:${item.signature}`, pipelineVersion: "9.9.9" });
}

const INSTALLER = { file: "Fixture-Setup.exe", key: "fixture/installers/windows/current/Fixture-Setup.exe" };
const UPDATERS = ["windows-x86_64", "windows-aarch64"].map((platform) => ({ file: "Fixture.exe", signature: "Fixture.exe.sig", platform, key: "fixture/updates/windows/current/Fixture.exe" }));
const routeRefused = (why) => (error) => error.code === "PUBLICATION_ROUTE_INVALID" && why.test(error.message);

test("patch registers a free updater manifest backed by public installer-path objects", () => {
  const result = plan(sealedRelease({ installer: [INSTALLER], updater: UPDATERS }), "patch");
  assert.equal(result.route, "/v1/admin/apps/patches");
  // One installer and one updater object per OS, both public, and no signature file among them.
  assert.deepEqual(result.objects.map((object) => [object.bucket, object.key]), [
    ["rightapps-downloads", "fixture/installers/windows/current/Fixture-Setup.exe"],
    ["rightapps-downloads", "fixture/installers/windows/current/Fixture.exe"],
  ]);
  assert.equal(result.body.platform, "windows");
  assert.equal(result.body.manifest.tier, "patch");
  assert.equal(result.body.manifest.platforms["windows-x86_64"].url, `${RIGHT_SUITE_PUBLIC_INSTALLER_BASE}/fixture/installers/windows/current/Fixture.exe`);
  const { schema, appKey, appVersion, tier, platform, pipelineVersion, artifacts } = result.body.artifactManifest;
  assert.deepEqual({ schema, appKey, appVersion, tier, platform, pipelineVersion }, { schema: 1, appKey: "fixture", appVersion: "1.2.3", tier: "patch", platform: "windows", pipelineVersion: "9.9.9" });
  assert.deepEqual(artifacts.map((artifact) => [artifact.kind, artifact.r2Key]), [
    ["installer", "fixture/installers/windows/current/Fixture-Setup.exe"],
    ["updater", "fixture/installers/windows/current/Fixture.exe"],
  ]);
  assert.match(artifacts[1].updaterSignature, /^signature:/);
});

test("routes feature updates to the Pro-gated release endpoint", () => {
  const result = plan(sealedRelease({ installer: [INSTALLER], updater: UPDATERS }), "update");
  assert.equal(result.route, "/v1/admin/apps/releases");
  assert.equal(result.body.manifest.tier, "update");
  assert.equal(result.body.platform, "windows");
  assert.deepEqual(result.objects.map((object) => [object.bucket, object.key]), [["rightapps-updates", "fixture/updates/windows/current/Fixture.exe"]]);
  assert.equal(result.body.artifactManifest.tier, "update");
  assert.deepEqual(result.body.artifactManifest.artifacts.map((artifact) => [artifact.kind, artifact.r2Key]), [["updater", "fixture/updates/windows/current/Fixture.exe"]]);
});

test("allows an installer-only patch without registering an updater manifest", () => {
  const result = plan(sealedRelease({ installer: [INSTALLER] }), "patch");
  assert.deepEqual(result.objects.map((object) => [object.bucket, object.key]), [["rightapps-downloads", INSTALLER.key]]);
  assert.equal(result.body, null);
});

test("refuses to publish without a valid tier, and reads none from the environment", () => {
  const result = spawnSync(process.execPath, [publisher, "--platform", "win", "--dry-run"], {
    encoding: "utf8",
    env: unmanagedEnv(process.env, { RIGHT_RELEASE_TIER: "patch" }),
  });
  assert.notEqual(result.status, 0);
  assert.match(result.stderr, /tier is required \(patch\|update\)/);
});

test("refuses an unknown distribution provider", () => {
  assert.throws(() => desktopPublisher({ distribution: { provider: "s3" } }), /distribution\.provider must be r2-rightapps or github-releases/);
});

test("github-releases routes the sealed bundle and names it in latest.json by its release URL", () => {
  const bundle = "Fixture_1.2.3_x64-setup.exe";
  const release = sealedRelease({ updater: [{ file: bundle, signature: `${bundle}.sig`, platform: "windows-x86_64" }], distribution: { provider: "github-releases", repository: "Orthic-Labs/Fixture" } });
  const { routes } = desktopRoutes({ config: release.config, platform: "win", tier: "update", manifest: release.manifest });
  assert.deepEqual(routes.map((route) => [route.name, route.signature]), [[bundle, `${bundle}.sig`]]);
  const tag = githubTag("1.2.3");
  const url = githubAssetUrl("Orthic-Labs/Fixture", tag, bundle);
  const latest = buildLatestJson({ version: "1.2.3", notes: "n", pubDate: "2026-01-01T00:00:00.000Z", platforms: { "windows-x86_64": { signature: "s", url } } });
  assert.equal(latest.platforms["windows-x86_64"].url, `https://github.com/Orthic-Labs/Fixture/releases/download/v1.2.3/${bundle}`);
  for (const legacy of RIGHT_SUITE_LEGACY_HOSTS) assert.ok(!JSON.stringify(latest).includes(legacy), legacy);
});

test("github-releases refuses a missing or malformed repository", () => {
  for (const repository of [undefined, "not a repo"]) {
    assert.throws(() => assertGitHubRepository(repository), /distribution\.repository must be owner\/repo/);
  }
});

test("github-releases refuses a platform that is not a Tauri updater target", () => {
  assert.throws(() => assertUpdaterPlatform("windows-x64"), (error) => error.code === "PUBLICATION_UPDATER_PLATFORM_INVALID");
});

const versionedRelease = () => sealedRelease({
  installer: [{ file: "Fixture-Setup.exe", key: "fixture/installers/windows/1.2.3/Fixture-Setup.exe" }],
  updater: [{ file: "Fixture.exe", signature: "Fixture.exe.sig", platform: "windows-x86_64", key: "fixture/1.2.3/windows/Fixture.exe" }],
});

test("refuses versioned R2 object keys that would accumulate old releases", () => {
  assert.throws(() => plan(versionedRelease(), "patch"), routeRefused(/key must belong to the selected app, tier and platform/));
  const named = sealedRelease({ installer: [{ file: "Fixture-Setup.exe", key: "fixture/installers/windows/current/Fixture_1.2.3_x64.exe" }] });
  assert.throws(() => plan(named, "patch"), routeRefused(/versioned filename on a current route/));
});

test("refuses versioned updater object keys for gated feature updates", () => {
  assert.throws(() => plan(versionedRelease(), "update"), routeRefused(/key must belong to the selected app, tier and platform/));
});

test("requires a sealed release id before credentials or the first patch upload", () => {
  const dir = tempRoot("right-publish-test-");
  // The publisher gets a scratch home, none of this shell's credentials, and a closed local proxy for anything it would send.
  const env = unmanagedEnv(withoutCredentials(process.env), {
    ...scratchHome(),
    NODE_USE_ENV_PROXY: "1",
    HTTP_PROXY: "http://127.0.0.1:9",
    HTTPS_PROXY: "http://127.0.0.1:9",
    NO_PROXY: "",
    APPDATA: path.join(dir, "empty-appdata"),
    RIGHTAPPS_RELEASE_TOKEN_FILE: path.join(dir, "missing-release-token"),
    RIGHTAPPS_ADMIN_TOKEN: "expired-admin-session",
  });
  delete env.RIGHTAPPS_RELEASE_TOKEN;
  for (const tier of [["--tier", "patch"], ["--tier=patch"]]) {
    const result = spawnSync(process.execPath, [publisher, "--platform", "win", ...tier], { encoding: "utf8", env });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, /--release <sealed-id> is required/);
    assert.doesNotMatch(result.stdout, /UPLOAD /, "credential preflight must run before R2 mutation");
  }
});

test("patch uploads the versioned MSIX install source and refuses a malformed versioned key", () => {
  const mk = (versionedKey) => sealedRelease({ installer: [{ file: "Fixture.msix", key: "fixture/installers/windows/current/Fixture.msix", versionedKey }] });
  const ok = plan(mk("fixture/installers/windows/versions/1.2.3/Fixture_1.2.3.0.msix"), "patch");
  assert.deepEqual(ok.objects.map((object) => [object.key, object.immutable]), [
    ["fixture/installers/windows/current/Fixture.msix", false],
    ["fixture/installers/windows/versions/1.2.3/Fixture_1.2.3.0.msix", true],
  ]);
  assert.throws(() => plan(mk("fixture/installers/windows/current/Fixture_1.2.3.0.msix"), "patch"), routeRefused(/current\/Fixture_1\.2\.3\.0\.msix/));
});

// A real minisign key whose public text and signatures carry `keyIdHex`, standing in for keys the contract does not list.
function minisignKey(keyIdHex) {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const keyIdLe = Buffer.from(keyIdHex, "hex").reverse();
  const publicKeyText = Buffer.from(`untrusted comment: minisign public key: ${keyIdHex}\n${Buffer.concat([Buffer.from("Ed"), keyIdLe, publicKey.export({ format: "der", type: "spki" }).subarray(-32)]).toString("base64")}\n`).toString("base64");
  const sign = (bytes) => {
    const raw = Buffer.concat([Buffer.from("Ed"), keyIdLe, cryptoSign(null, bytes, privateKey)]);
    const comment = "timestamp:1\tfile:fixture";
    const global = cryptoSign(null, Buffer.concat([raw.subarray(10), Buffer.from(comment)]), privateKey);
    return Buffer.from(`untrusted comment: signature from tauri secret key\n${raw.toString("base64")}\ntrusted comment: ${comment}\n${global.toString("base64")}\n`).toString("base64");
  };
  return { keyId: keyIdHex, publicKeyText, sign };
}

// The publisher's per-artifact trust rules, in the order it applies them. `keys` replaces the contract's key list so a suite
// app can be signed for; leave it out to use the real contract.
function sealedGate({ app, keyId, publicKey, bytes, signature, keys }) {
  const trust = resolveUpdaterTrust({ app, configuredPublicKey: publicKey, configuredKeyId: keyId, keys });
  assertUpdaterKeyId(signature, trust.keyId, "signature of Fixture.exe", { app, keys });
  assertUpdaterSignature(bytes, signature, trust.publicKey, "signature of Fixture.exe");
  return trust;
}

const gateBytes = Buffer.from("signed updater");
const listed = (...keys) => keys.map((key) => ({ kid: key.keyId, publicKey: key.publicKeyText, notAfter: null, notAfterUnix: null }));

test("a sealed publish for a suite app needs no key declaration and accepts the key its id names", () => {
  const current = minisignKey("1111111111111111");
  const trust = sealedGate({ app: "mailright", keyId: current.keyId, bytes: gateBytes, signature: current.sign(gateBytes), keys: listed(current) });
  assert.equal(trust.keyId, current.keyId);
  assert.equal(trust.publicKey, current.publicKeyText);
  // Naming the key is not enough: the bytes must still verify under it.
  assert.throws(
    () => sealedGate({ app: "mailright", keyId: current.keyId, bytes: Buffer.from("tampered"), signature: current.sign(gateBytes), keys: listed(current) }),
    /PUBLICATION_SIGNATURE_INVALID/,
  );
});

test("a sealed publish for a suite app refuses a signature by another key id, even a listed one", () => {
  const current = minisignKey("1111111111111111");
  const other = minisignKey("2222222222222222");
  assert.throws(
    () => sealedGate({ app: "mailright", keyId: current.keyId, bytes: gateBytes, signature: other.sign(gateBytes), keys: listed(current, other) }),
    (error) => error.code === "PUBLICATION_SIGNATURE_KEY_MISMATCH" && /signature of Fixture\.exe was not made by updater key 1111111111111111 \(found 2222222222222222\)/.test(error.message),
  );
});

test("a sealed publish for a suite app with no updaterKeyId is pinned to the contract signing key", () => {
  const stranger = minisignKey("3333333333333333");
  assert.throws(
    () => sealedGate({ app: "pulse", bytes: gateBytes, signature: stranger.sign(gateBytes) }),
    (error) => error.code === "PUBLICATION_SIGNATURE_KEY_MISMATCH" && error.message.includes(`was not made by updater key ${RIGHT_SUITE_UPDATER_SIGNING_KEY_ID} (found 3333333333333333)`),
  );
});

test("a sealed publish for a suite app refuses a declared key that is not the contract's, from any config field", () => {
  const own = minisignKey("2222222222222222");
  const appRoot = tempRoot("right-publish-trust-");
  const trust = (distribution, updater = {}) => desktopUpdaterTrust({ config: { app: "scraperight", distribution }, target: { updater }, appRoot, platform: "win" });
  const refused = (error) => error.code === "PUBLICATION_SIGNATURE_KEY_MISMATCH" && /suite apps do not declare their own/.test(error.message);
  assert.equal(trust({}).keyId, RIGHT_SUITE_UPDATER_SIGNING_KEY_ID);
  for (const field of ["updaterPublicKey", "updaterPubkey"]) assert.throws(() => trust({ [field]: own.publicKeyText }), refused);
  for (const field of ["pubkey", "publicKey"]) assert.throws(() => trust({}, { [field]: own.publicKeyText }), refused);
});

test("a sealed publish for a suite app refuses a key id the contract does not accept", () => {
  const own = minisignKey("1111111111111111");
  assert.throws(
    () => sealedGate({ app: "cutright", keyId: own.keyId, bytes: gateBytes, signature: own.sign(gateBytes) }),
    (error) => error.code === "PUBLICATION_SIGNATURE_KEY_MISMATCH" && /is not an updater key in the Right Suite contract/.test(error.message),
  );
});

test("a sealed publish for an app outside the suite still fails closed without a declared key, and a declared key needs no id", () => {
  const own = minisignKey("1111111111111111");
  const signature = own.sign(gateBytes);
  assert.throws(() => sealedGate({ app: "ember", bytes: gateBytes, signature }), (error) => error.code === "PUBLICATION_SIGNATURE_UNVERIFIABLE");
  const trust = sealedGate({ app: "ember", publicKey: own.publicKeyText, bytes: gateBytes, signature });
  assert.deepEqual({ ...trust }, { keyId: undefined, publicKey: own.publicKeyText, suite: false });
  assert.throws(() => sealedGate({ app: "ember", publicKey: own.publicKeyText, keyId: "2222222222222222", bytes: gateBytes, signature }), /PUBLICATION_SIGNATURE_KEY_MISMATCH/);
  assert.throws(() => sealedGate({ app: "ember", publicKey: own.publicKeyText, bytes: Buffer.from("tampered"), signature }), /PUBLICATION_SIGNATURE_INVALID/);
});
