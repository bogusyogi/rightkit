import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, expect, it } from "vitest";
import { legalPoliciesModule } from "../src/tooling";

let directory: string;
beforeEach(() => { directory = mkdtempSync(path.join(tmpdir(), "legal-module-")); });
afterEach(() => rmSync(directory, { recursive: true, force: true }));

const plugin = (writeReceipt: boolean) => legalPoliciesModule({
  name: "legal", moduleId: "virtual:legal", appKey: "app", productName: "App", paid: false, effectiveDate: "2026-01-01", acceptanceVersion: "app-1",
  publicUrlBase: "https://example.app/legal/", receiptFile: path.join(directory, "receipt.json"), writeReceipt, receiptMismatch: "stale receipt",
});
const context = { error(message: string): never { throw new Error(message); } };

it("serves the documents only while the committed receipt matches them", () => {
  const id = plugin(false).resolveId("virtual:legal")!;
  expect(plugin(false).resolveId("other")).toBeNull();
  expect(plugin(false).load.call(context, "other")).toBeNull();
  expect(() => plugin(false).load.call(context, id)).toThrow("stale receipt");
  const written = plugin(true).load.call(context, id);
  expect(written).toContain('export const LEGAL_VERSION = "app-1";');
  expect(written).not.toMatch(/Damned Ventures|payment|refund|purchase/i);
  expect(plugin(false).load.call(context, id)).toBe(written);
  const file = path.join(directory, "receipt.json");
  const receipt = JSON.parse(readFileSync(file, "utf8"));
  expect(Object.keys(receipt)).toEqual(["version", "documentsHash", "legacyHash", "documents"]);
  writeFileSync(file, JSON.stringify({ ...receipt, version: "app-0" }));
  expect(() => plugin(false).load.call(context, id)).toThrow("stale receipt");
});
