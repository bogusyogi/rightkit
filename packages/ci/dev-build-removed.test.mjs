// There is one build (GATE-CONTRACT GC-A15, bogusyogi/rightkit#2053): the dev build concept is refused, never ignored.
import assert from "node:assert/strict";
import test from "node:test";
import { validateManifest } from "./manifest.mjs";

const DEV_ARTIFACT_REMOVED = "devArtifact was removed: there is one build (GATE-CONTRACT GC-A15); use the release-candidate lane for a signed, notarized build (bogusyogi/rightkit#2053)";

const base = () => ({
  schemaVersion: 1,
  compile: "github-actions-only",
  profile: "rust-hybrid",
  lanes: ["ci"],
  matrix: { os: ["macos-15", "windows-2025"], node: ["26.15.0"] },
  packageManager: "pnpm@12.29.0",
  templateVersion: "1",
});

test("a manifest that still has devArtifact is refused with the removal message", () => {
  for (const devArtifact of [
    { mac: "unsigned", macAppPath: "target/release/bundle/macos/App.app" },
    { mac: "sign", parallel: true, buildScript: "build:dev", macAppPath: "target/release/bundle/macos/App.app" },
    {},
    null,
  ]) {
    const result = validateManifest({ ...base(), devArtifact });
    assert.equal(result.valid, false);
    assert.ok(result.errors.includes(DEV_ARTIFACT_REMOVED), `expected the removal message, got ${JSON.stringify(result.errors)}`);
  }
});

test("a manifest without devArtifact never reports the removal", () => {
  assert.ok(!validateManifest(base()).errors.includes(DEV_ARTIFACT_REMOVED));
});

test("candidate.devQualification is refused with the removal message", () => {
  const manifest = {
    ...base(),
    lanes: ["ci", "release-candidate"],
    candidate: { devQualification: { buildScript: "build:dev", journeyScript: "journeys" } },
  };
  const { errors } = validateManifest(manifest);
  assert.ok(errors.some((error) => error.startsWith("candidate.devQualification was removed: there is one build (GATE-CONTRACT GC-A15)")), JSON.stringify(errors));
});

test("signExisting.macPayloadMetadataSource is refused as an unknown field", () => {
  const manifest = {
    ...base(),
    lanes: ["ci", "sign-existing"],
    signExisting: { macSignManifest: "build/sign-manifest.json", macPayloadMetadata: "payload.json", macPayloadMetadataSource: "dist/payload.json" },
  };
  const { errors } = validateManifest(manifest);
  assert.ok(errors.includes("unknown signExisting field: macPayloadMetadataSource"), JSON.stringify(errors));
});
