import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { generateCargoNotices, withCargoProvenance } from "./cargo-license-notices.mjs";
import { CONSUMER_CONTRACT_RULES } from "./consumer-contracts.mjs";
import { thirdPartyCargoDepsDigest, thirdPartyPnpmDepsDigest } from "./license-notice-deps.mjs";
import { renderNpmNotices } from "./npm-license-notices.mjs";

const noticeRule = CONSUMER_CONTRACT_RULES.find((r) => r.id === "notice-lock-digest");

const cargoLock = (appVersion, serdeVersion = "1.0.215") => `version = 4

[[package]]
name = "my-app"
version = "${appVersion}"
dependencies = [
 "serde",
]

[[package]]
name = "serde"
version = "${serdeVersion}"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "aaa"
`;

const pnpmLock = (appSpec, depVersion = "1.2.3") => `lockfileVersion: '9.0'

importers:
  .:
    dependencies:
      my-pkg:
        specifier: ${appSpec}
        version: ${appSpec}

packages:
  foo@${depVersion}:
    resolution: {integrity: sha512-aaa}
`;

test("thirdPartyCargoDepsDigest ignores app version bumps and changes on third-party changes", () => {
  assert.equal(thirdPartyCargoDepsDigest(cargoLock("0.1.0")), thirdPartyCargoDepsDigest(cargoLock("0.1.1")));
  assert.notEqual(thirdPartyCargoDepsDigest(cargoLock("0.1.0", "1.0.215")), thirdPartyCargoDepsDigest(cargoLock("0.1.0", "1.0.216")));
});

test("thirdPartyPnpmDepsDigest ignores importer changes and changes on third-party package changes", () => {
  assert.equal(thirdPartyPnpmDepsDigest(pnpmLock("1.0.0")), thirdPartyPnpmDepsDigest(pnpmLock("2.0.0")));
  assert.notEqual(thirdPartyPnpmDepsDigest(pnpmLock("1.0.0", "1.2.3")), thirdPartyPnpmDepsDigest(pnpmLock("1.0.0", "1.2.4")));
});

test("generateCargoNotices and notice-lock-digest stay green across app version bumps", () => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-notice-deps-"));
  try {
    fs.writeFileSync(path.join(dir, "Cargo.lock"), cargoLock("1.0.0"));
    fs.writeFileSync(path.join(dir, "rust-licenses.hbs"), "t");
    fs.writeFileSync(path.join(dir, "Cargo.toml"), "[package]\nname='my-app'\n");
    const config = { app: "Demo", legal: { cargoNotices: { output: "THIRD_PARTY_RUST_LICENSES.html", template: "rust-licenses.hbs", manifestPath: "Cargo.toml" } } };
    const run = (args) => {
      fs.writeFileSync(args[args.indexOf("--output-file") + 1], "<html><body><p>serde</p></body></html>");
      return { status: 0, stdout: "" };
    };
    const exists = (file) => String(file).endsWith(".git") ? path.dirname(file) === dir : fs.existsSync(file);
    generateCargoNotices({ appRoot: dir, config, run, exists });
    const generated = fs.readFileSync(path.join(dir, "THIRD_PARTY_RUST_LICENSES.html"), "utf8");
    assert.match(generated, /Build provenance: Demo; inputs: Cargo\.lock deps-sha256=[0-9a-f]{64}; generated-by=right-release license-notices cargo/);
    assert.doesNotMatch(generated, /Demo 1\.0\.0/, "app version must not be embedded");

    // Bump app version only
    fs.writeFileSync(path.join(dir, "Cargo.lock"), cargoLock("1.0.1"));
    assert.equal(generateCargoNotices({ appRoot: dir, config, run, exists, check: true }).upToDate, true);
    assert.deepEqual(noticeRule.run({ root: dir, files: ["Cargo.lock", "THIRD_PARTY_RUST_LICENSES.html"] }), []);

    // Bump third-party crate version
    fs.writeFileSync(path.join(dir, "Cargo.lock"), cargoLock("1.0.1", "1.0.216"));
    assert.equal(generateCargoNotices({ appRoot: dir, config, run, exists, check: true }).upToDate, false);
    const findings = noticeRule.run({ root: dir, files: ["Cargo.lock", "THIRD_PARTY_RUST_LICENSES.html"] });
    assert.equal(findings.length, 1);
    assert.match(findings[0].problem, /third-party dependency set/);
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test("renderNpmNotices omits app version and uses deps-sha256 when depsHash is provided", () => {
  const depsHash = thirdPartyPnpmDepsDigest(pnpmLock("1.0.0"));
  const { html } = renderNpmNotices({ productName: "Demo", depsHash, packages: [] });
  assert.match(html, new RegExp(`Build provenance: Demo; inputs: pnpm-lock\\.yaml deps-sha256=${depsHash}; generated-by=right-release license-notices npm`));
  assert.doesNotMatch(html, /Demo 1\.0\.0/);
  assert.match(withCargoProvenance("<html><body></body></html>", { productName: "Demo", locks: [{ ref: "Cargo.lock", depsSha256: "a".repeat(64) }] }), /Cargo\.lock deps-sha256=a{64}/);
});
