import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import test from "node:test";
import { materialAcceptanceDigest } from "../dist/index.js";
import { applyManifestSnapshot, assertNoticeProvenance, planManifestSnapshot } from "../dist/tooling.js";

const sha = (text) => createHash("sha256").update(text).digest("hex");
const SHARED = { license: "LICENSE.md", eula: "EULA.md", acceptable_use: "ACCEPTABLE_USE.md" };
const PRODUCT = { product_schedule: "PRODUCT_SCHEDULE.md", privacy_notice: "PRIVACY_NOTICE.md" };
const doc = (id, role, file) => ({ id, role, path: file, sha256: "0".repeat(64) });

function fixture(t) {
  const root = mkdtempSync(path.join(tmpdir(), "legal-snapshot-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const masters = path.join(root, "masters");
  const app = path.join(root, "app");
  mkdirSync(path.join(masters, "products/demo"), { recursive: true });
  mkdirSync(path.join(app, "legal"), { recursive: true });
  const files = { "LICENSE.md": "lic", "EULA.md": "eula", "ACCEPTABLE_USE.md": "aup" };
  for (const [name, text] of Object.entries(files)) writeFileSync(path.join(masters, name), text);
  writeFileSync(path.join(masters, "products/demo/PRODUCT_SCHEDULE.md"), "sched");
  writeFileSync(path.join(masters, "products/demo/PRIVACY_NOTICE.md"), "priv");
  for (const name of [...Object.values(SHARED), ...Object.values(PRODUCT)]) {
    writeFileSync(path.join(app, "legal", name), "stale");
  }
  writeFileSync(path.join(app, "legal/THIRD_PARTY_NOTICES.md"), "tp");
  writeFileSync(
    path.join(app, "legal/legal-manifest.json"),
    JSON.stringify({
      appKey: "demo",
      documents: [
        doc("l", "license", "LICENSE.md"),
        doc("e", "eula", "EULA.md"),
        doc("a", "acceptable_use", "ACCEPTABLE_USE.md"),
        doc("s", "product_schedule", "PRODUCT_SCHEDULE.md"),
        doc("p", "privacy_notice", "PRIVACY_NOTICE.md"),
        doc("t", "third_party_notices", "THIRD_PARTY_NOTICES.md"),
      ],
      appendices: [],
    }),
  );
  return { app, masters };
}

const snapshot = (mastersDir) => ({ mastersDir, shared: SHARED, product: PRODUCT });

test("snapshot sync copies masters and rebinds every manifest hash", (t) => {
  const { app, masters } = fixture(t);
  const plan = planManifestSnapshot(snapshot(masters), app);
  assert.equal(plan.copies.length, 5);
  applyManifestSnapshot(plan);
  assert.equal(readFileSync(path.join(app, "legal/EULA.md"), "utf8"), "eula");
  assert.equal(readFileSync(path.join(app, "legal/PRIVACY_NOTICE.md"), "utf8"), "priv");
  const manifest = JSON.parse(readFileSync(path.join(app, "legal/legal-manifest.json"), "utf8"));
  assert.equal(manifest.documents.find((d) => d.id === "e").sha256, sha("eula"));
  assert.equal(manifest.documents.find((d) => d.id === "t").sha256, sha("tp"));
  const again = planManifestSnapshot(snapshot(masters), app);
  assert.deepEqual([again.copies.length, again.manifestDrift.length], [0, 0]);
});

test("snapshot sync refuses a missing canonical master", (t) => {
  const { app } = fixture(t);
  assert.throws(() => planManifestSnapshot(snapshot(path.join(app, "nope")), app), /master missing/);
});

test("the material digest ignores notice-only changes but reacts to a material EULA change", () => {
  const entry = (role, treatment, material, digit) => ({
    ...doc(role, role, `${role}.md`),
    title: role,
    version: "1",
    publicUrl: `https://example.invalid/${role}`,
    treatment,
    material,
    sha256: digit.repeat(64),
  });
  const manifest = {
    schema: 2,
    suite: "right-suite-desktop",
    appKey: "demo",
    productName: "Demo",
    licensor: "Example Ltd",
    effectiveDate: "2026-01-01",
    acceptanceVersion: "1",
    documents: [
      entry("license", "agree", true, "1"),
      entry("eula", "agree", true, "a"),
      entry("acceptable_use", "agree", true, "2"),
      entry("product_schedule", "agree", true, "3"),
      entry("privacy_notice", "acknowledge", true, "4"),
      entry("third_party_notices", "notice", false, "c"),
    ],
    appendices: [],
  };
  const baseline = materialAcceptanceDigest(manifest);
  const changed = (role) => {
    const next = structuredClone(manifest);
    next.documents.find((d) => d.role === role).sha256 = "b".repeat(64);
    return materialAcceptanceDigest(next);
  };
  assert.equal(changed("third_party_notices"), baseline, "a notices-only change must not re-prompt");
  assert.notEqual(changed("eula"), baseline, "a material EULA change must re-prompt");
});

test("the notice provenance check fails when an input lock drifts", (t) => {
  const { app } = fixture(t);
  writeFileSync(path.join(app, "package.json"), JSON.stringify({ version: "1.0.0" }));
  writeFileSync(path.join(app, "Cargo.lock"), "lock");
  const notices = `Cargo.lock sha256=${sha("lock")}`;
  writeFileSync(path.join(app, "legal/THIRD_PARTY_NOTICES.md"), notices);
  const manifestFile = path.join(app, "legal/legal-manifest.json");
  const manifest = JSON.parse(readFileSync(manifestFile, "utf8"));
  manifest.documents.find((d) => d.id === "t").sha256 = sha(notices);
  writeFileSync(manifestFile, JSON.stringify(manifest));
  const config = {
    locks: ["Cargo.lock"],
    notices: { path: "THIRD_PARTY_NOTICES.md", label: "notices" },
    appendices: [],
    rewrites: [],
    requirements: [
      { file: "THIRD_PARTY_NOTICES.md", label: "Cargo.lock", text: ({ hashes }) => `sha256=${hashes["Cargo.lock"]}` },
    ],
  };
  assert.doesNotThrow(() => assertNoticeProvenance(config, app));
  writeFileSync(path.join(app, "Cargo.lock"), "lock\n# drift\n");
  assert.throws(() => assertNoticeProvenance(config, app), /Cargo\.lock.*drift/i);
});
