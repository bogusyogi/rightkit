import { describe, expect, it, vi } from "vitest";
import {
  configureLegal,
  legalDocumentText,
  legalGateTexts,
  quitOrExit,
} from "../src/state/legal.js";

const role = (name: string, treatment: string, material: boolean) => ({
  id: name,
  role: name,
  title: `Suite ${name}`,
  version: "1",
  sha256: "a".repeat(64),
  path: `${name}.md`,
  publicUrl: `https://example.test/${name}`,
  treatment,
  material,
});

const manifest = {
  schema: 2,
  suite: "right-suite-desktop",
  appKey: "sample",
  productName: "Sample",
  licensor: "Example",
  acceptanceVersion: "1",
  effectiveDate: "2026-01-01",
  documents: [
    role("license", "agree", true),
    role("eula", "agree", true),
    role("acceptable_use", "agree", true),
    role("product_schedule", "agree", true),
    role("privacy_notice", "acknowledge", true),
    role("third_party_notices", "notice", false),
  ],
};

describe("the legal gate's documents", () => {
  it("drops the notices, shortens the long titles and carries the bundled text", () => {
    configureLegal({
      manifest,
      contract: { acceptanceVersion: "1", materialSha256: "b".repeat(64) },
      texts: { "../legal/eula.md": "the terms" },
    });
    const rows = legalGateTexts();
    expect(rows.map((row) => row.title)).toEqual([
      "License",
      "End User License Agreement",
      "Acceptable Use Policy",
      "Suite product_schedule",
      "Suite privacy_notice",
    ]);
    expect(rows[1]).toEqual({ title: "End User License Agreement", url: "https://example.test/eula", content: "the terms", contentFormat: "markdown" });
    expect(legalDocumentText("eula.md")).toBe("the terms");
    expect(legalDocumentText("license.md")).toBe("");
  });
});

describe("declining the terms", () => {
  it("only quits when the quit works", async () => {
    const exit = vi.fn(async () => {});
    const onQuitFailed = vi.fn();
    await quitOrExit({ quit: async () => {}, onQuitFailed, exit })();
    expect(exit).not.toHaveBeenCalled();
    expect(onQuitFailed).not.toHaveBeenCalled();
  });

  it("records a failed quit and exits, even when recording fails", async () => {
    const exit = vi.fn(async () => {});
    await quitOrExit({
      quit: async () => { throw new Error("no"); },
      onQuitFailed: async () => { throw new Error("log"); },
      exit,
    })();
    expect(exit).toHaveBeenCalledTimes(1);
  });
});
