import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import {
  assertFinalLegalSnapshot,
  completeNpmProductionGroups,
  generateNpmLicenseAppendix,
  npmProductionClosure,
  syncLegalSnapshot,
  type LegalSnapshotConfig,
} from "../src/tooling";

const roots: string[] = [];
afterEach(() => {
  for (const root of roots.splice(0)) rmSync(root, { recursive: true, force: true });
});

const sha = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex");

function fixture() {
  const root = mkdtempSync(path.join(tmpdir(), "legal-tooling-"));
  roots.push(root);
  const write = (name: string, text: string) => {
    mkdirSync(path.dirname(path.join(root, name)), { recursive: true });
    writeFileSync(path.join(root, name), text);
  };
  write("package.json", JSON.stringify({ name: "example", productName: "Example & Co", version: "1.2.3" }));
  write("pnpm-lock.yaml", "lockfileVersion: 9\n");
  write("masters/privacy.md", "# Privacy\nFinal policy\n");
  write("legal/notices.template.md", "Example {{version}} effective {{effectiveDate}}; lock {{lock}}\n");
  write("legal/appendix.html", "<p>Licenses</p>\n");
  const config = {
    profile: "oss", appKey: "example", productName: "Example", licensor: "Example Ltd",
    effectiveDate: "2026-10-17", acceptanceVersion: "example-v1", draftAcceptanceVersion: "example-draft-v1",
    sourceRoot: "masters",
    documents: [
      { id: "privacy", role: "privacy_notice", title: "Privacy", version: "1", path: "privacy.md", source: "privacy.md", publicUrl: "https://example.com/privacy", treatment: "acknowledge", material: false },
      { id: "notices", role: "third_party_notices", title: "Notices", version: "1", path: "notices.md", publicUrl: "https://example.com/notices", treatment: "notice", material: false },
    ],
    appendices: [{ id: "licenses", title: "Licenses", path: "appendix.html" }],
    notices: { template: "notices.template.md", path: "notices.md", hashes: { lock: "pnpm-lock.yaml" } },
  } as unknown as LegalSnapshotConfig;
  return { root, write, config };
}

describe("legal snapshot sync", () => {
  it("creates documents, notices, hashes and the gate contract from config", () => {
    const { root, config } = fixture();
    const result = syncLegalSnapshot(config, root);
    const bytes = readFileSync(path.join(root, "legal/privacy.md"));
    expect(result.manifest.documents[0]!.sha256).toBe(sha(bytes));
    expect(result.contract.draft).toBe(false);
    expect(readFileSync(path.join(root, "legal/notices.md"), "utf8")).toMatch(/Example 1\.2\.3 effective 2026-10-17; lock [a-f0-9]{64}/);
    expect(assertFinalLegalSnapshot(config, root)).toEqual(result.manifest);
    const before = readFileSync(path.join(root, "legal/legal-manifest.json"), "utf8");
    syncLegalSnapshot(config, root);
    expect(readFileSync(path.join(root, "legal/legal-manifest.json"), "utf8")).toBe(before);
  });

  it("uses the draft version for draft text; final rejects draft and TBD without reading masters", () => {
    const { root, config, write } = fixture();
    for (const marker of ["DRAFT: pending approval", "[TBD: address]"]) {
      write("masters/privacy.md", marker);
      expect(syncLegalSnapshot(config, root).contract.acceptanceVersion).toBe("example-draft-v1");
      expect(() => assertFinalLegalSnapshot(config, root)).toThrow();
    }
    write("masters/privacy.md", "Final");
    syncLegalSnapshot(config, root);
    rmSync(path.join(root, "masters"), { recursive: true });
    expect(() => assertFinalLegalSnapshot(config, root)).not.toThrow();
    write("legal/privacy.md", "[TBD]");
    expect(() => assertFinalLegalSnapshot(config, root)).toThrow(/draft\/\[TBD/);
  });

  it("final rejects a stale document, appendix, gate contract and changed descriptors", () => {
    const { root, config, write } = fixture();
    for (const [file, text, pattern] of [
      ["legal/privacy.md", "changed", /hash mismatch/],
      ["legal/appendix.html", "changed", /hash mismatch/],
      ["src/generated/legal-contract.json", "{}", /stale gate/],
    ] as const) {
      syncLegalSnapshot(config, root);
      const previous = readFileSync(path.join(root, file));
      write(file, text);
      expect(() => assertFinalLegalSnapshot(config, root)).toThrow(pattern);
      write(file, previous.toString("utf8"));
    }
    expect(() => assertFinalLegalSnapshot({ ...config, productName: "Changed" }, root)).toThrow(/descriptors differ/);
  });

  it("refuses invalid config, missing inputs and unsafe paths before any write", () => {
    const { root, config } = fixture();
    syncLegalSnapshot(config, root);
    const before = readFileSync(path.join(root, "legal/legal-manifest.json"), "utf8");
    const modifiers: Array<(c: LegalSnapshotConfig) => void> = [
      (c) => { c.documents[0]!.source = "../outside"; },
      (c) => { c.documents[0]!.path = "../outside"; },
      (c) => { c.appendices![0]!.path = "missing.html"; },
      (c) => { c.notices!.hashes = {}; },
      (c) => { c.documents[0]!.publicUrl = "http://example.com"; },
      (c) => { c.contractPath = "../outside.json"; },
    ];
    for (const modify of modifiers) {
      const altered = structuredClone(config);
      modify(altered);
      expect(() => syncLegalSnapshot(altered, root)).toThrow();
      expect(readFileSync(path.join(root, "legal/legal-manifest.json"), "utf8")).toBe(before);
    }
  });

  it("refuses a legal directory that is a symlink pointing outside the app root, before any write", () => {
    const { root, config } = fixture();
    const outside = mkdtempSync(path.join(tmpdir(), "legal-tooling-outside-"));
    roots.push(outside);
    rmSync(path.join(root, "legal"), { recursive: true, force: true });
    symlinkSync(outside, path.join(root, "legal"));
    expect(() => syncLegalSnapshot(config, root)).toThrow(/resolves outside/);
    expect(readdirSync(outside)).toEqual([]);
  });

  it("keeps the proprietary material digest stable across notice regeneration and moves it on agreement change", () => {
    const { root, write, config } = fixture();
    delete config.profile;
    write("masters/agreement.md", "Approved agreement v1");
    for (const role of ["license", "eula", "acceptable_use", "product_schedule"] as const) {
      config.documents.push({
        id: role, role, title: role, version: "1", path: `${role}.md`, source: "agreement.md",
        publicUrl: `https://example.com/${role}`, treatment: "agree", material: true,
      });
    }
    const first = syncLegalSnapshot(config, root);
    write("legal/notices.template.md", "Regenerated notices {{version}} {{lock}}");
    const notices = syncLegalSnapshot(config, root);
    expect(first.contract.materialSha256).toBe(notices.contract.materialSha256);
    expect(first.manifest.documents[1]!.sha256).not.toBe(notices.manifest.documents[1]!.sha256);
    write("masters/agreement.md", "Approved agreement v2");
    const material = syncLegalSnapshot(config, root);
    expect(material.contract.materialSha256).not.toBe(first.contract.materialSha256);
    expect(material.contract.acceptanceVersion).toBe(config.acceptanceVersion);
    expect(() => assertFinalLegalSnapshot(config, root)).not.toThrow();
  });
});

describe("npm third-party notices", () => {
  it("escapes metadata and notices, scans every installed path, and excludes RightKit", () => {
    const { root, write } = fixture();
    write("deps/one/LICENSE", "Copyright <one> & rights\n");
    write("deps/two/LICENCE.txt", "Copyright <two>\n");
    mkdirSync(path.join(root, "deps/one/LICENSES"));
    const groups = { MIT: [
      { name: "@rightkit/internal", versions: ["1"], paths: ["missing"] },
      { name: "<pkg>", versions: ["1", "2"], paths: ["deps/two", "deps/one", "deps/one"] },
    ] };
    const result = generateNpmLicenseAppendix({ appRoot: root, groups });
    const html = readFileSync(result.output, "utf8");
    expect(result.packageCount).toBe(1);
    expect(result.fallbackCount).toBe(0);
    expect(html).toMatch(/Example &amp; Co/);
    expect(html).toMatch(/&lt;pkg&gt;/);
    expect(html).toMatch(/Copyright &lt;one&gt; &amp; rights/);
    expect(html).toMatch(/Copyright &lt;two&gt;/);
    expect(html).not.toMatch(/@rightkit\/internal/);
    expect(html).toMatch(/sha256=[a-f0-9]{64}/);
  });

  it("states the SPDX fallback explicitly for MIT and ISC, and fails for unsupported or path-less licenses", () => {
    const { root } = fixture();
    mkdirSync(path.join(root, "empty"));
    for (const license of ["MIT", "ISC"]) {
      const result = generateNpmLicenseAppendix({ appRoot: root, groups: { [license]: [{ name: "empty", versions: ["1"], paths: ["empty"] }] } });
      expect(result.fallbackCount).toBe(1);
      expect(readFileSync(result.output, "utf8")).toMatch(/not package-specific content/);
    }
    expect(() => generateNpmLicenseAppendix({ appRoot: root, groups: { UNKNOWN: [{ name: "empty", versions: ["1"], paths: ["empty"] }] } })).toThrow(/no SPDX fallback/);
    expect(() => generateNpmLicenseAppendix({ appRoot: root, groups: { MIT: [{ name: "empty", versions: ["1"], paths: [] }] } })).toThrow(/missing installed package path/);
  });

  it("keeps the production closure that pnpm's --prod listing drops (resolved optional-peer edge)", () => {
    const closure = npmProductionClosure([{
      dependencies: { legal: { version: "1", path: "/p/legal", dependencies: { release: { version: "2", path: "/p/release", dependencies: { "smol-toml": { version: "1.9.1", path: "/p/smol" } } } } } },
      devDependencies: { dev: { version: "4", path: "/p/dev" } },
    }]);
    expect([...closure.keys()].sort()).toEqual(["legal@1", "release@2", "smol-toml@1.9.1"]);
    const prod = { MIT: [{ name: "legal", versions: ["1"], paths: ["/p/legal"] }, { name: "release", versions: ["2"], paths: ["/p/release"] }] };
    const all = { ...prod, "MIT OR Apache-2.0": [{ name: "smol-toml", versions: ["1.9.1"], paths: ["/x/smol"] }] };
    const done = completeNpmProductionGroups(prod, closure, () => all);
    expect(done["MIT OR Apache-2.0"]).toEqual([{ name: "smol-toml", versions: ["1.9.1"], paths: ["/p/smol"] }]);
    expect(() => completeNpmProductionGroups(prod, closure, () => prod)).toThrow(/smol-toml@1.9.1 is in the production closure/);
    expect(() => npmProductionClosure({})).toThrow(/project array/);
  });
});
