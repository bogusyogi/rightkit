// The agreement an app ships as a `@rightkit/legal` manifest file: its version, the digest of the documents agreed to, the document
// links, the set the gate declares to the native receipt, and the "is this receipt current" check. No React.
import { readAcceptance } from "./Onboarding.js";
import type { LegalContract } from "./legal-settings.js";
import type { DeclaredLegalDocument, HistoricalLegalReceipt, LegalAcceptanceRecord } from "./types.js";

export interface LegalDocumentLink {
  title: string;
  url: string;
}

export interface ManifestLegalContract extends LegalContract {
  /** `acceptanceVersion` of the manifest. */
  version: string;
  /** SHA-256 hex of the material documents: `materialAcceptanceDigest` of `@rightkit/legal`. */
  documentsHash: string;
  /** The documents in manifest order. */
  links: readonly LegalDocumentLink[];
  /** The set to pass as `receiptDocuments`: every document in manifest order, `publicUrl` declared as `url`. */
  documents: readonly DeclaredLegalDocument[];
  /** See `legalReceiptCurrent`. */
  isCurrent(receipt: LegalAcceptanceRecord | HistoricalLegalReceipt | null | undefined): boolean;
}

/**
 * True only for a well-formed receipt of this version and documents hash. No receipt, a historical receipt
 * (`{ record, current: false }`), a malformed record or an empty contract is false.
 */
export function legalReceiptCurrent(receipt: unknown, contract: LegalContract): boolean {
  // `readAcceptance` refuses the historical wrapper too: it has no record fields of its own.
  if (receipt && typeof receipt === "object" && "current" in receipt) return false;
  const record = readAcceptance(receipt);
  return record !== undefined && record.version === contract.version && record.documentsHash === contract.documentsHash;
}

async function sha256Hex(text: string): Promise<string> {
  const subtle = globalThis.crypto?.subtle;
  if (!subtle) throw new Error("WebCrypto (crypto.subtle) is not available in this context");
  const digest = await subtle.digest("SHA-256", new TextEncoder().encode(text));
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

function required(value: unknown, name: string): string {
  if (typeof value !== "string" || !value.trim()) throw new Error(`The legal manifest has no ${name}.`);
  return value;
}

function materialInput(documents: readonly DeclaredLegalDocument[]): string {
  return documents
    .filter((d) => d.material === true)
    .map((d) => ({ role: d.role ?? "", line: `${d.role ?? ""}|${d.id ?? ""}|${d.version ?? ""}|${(d.sha256 ?? "").toLowerCase()}` }))
    .sort((a, b) => (a.role < b.role ? -1 : a.role > b.role ? 1 : 0))
    .map(({ line }) => line)
    .join("\n");
}

/**
 * Builds the contract from the text of the manifest file (a Vite host: `import text from "….json?raw"`). The digest
 * covers the material documents only, as the native `LegalManifest::from_json` does, so a change to the third-party
 * notices or the file's layout does not ask for the agreement again.
 * Rejects on a manifest without an acceptance version or without documents that have a title and a public URL.
 */
export async function createLegalContract(text: string): Promise<ManifestLegalContract> {
  if (typeof text !== "string") throw new TypeError("createLegalContract: pass the manifest file's text");
  const manifest = (JSON.parse(text) ?? {}) as { acceptanceVersion?: unknown; documents?: unknown };
  const version = required(manifest.acceptanceVersion, "acceptance version");
  if (!Array.isArray(manifest.documents) || manifest.documents.length === 0) throw new Error("The legal manifest has no documents.");
  const documents = (manifest.documents as Array<Record<string, unknown> | null>).map((entry) => {
    const d = entry ?? {};
    return Object.freeze({
      id: d.id,
      role: d.role,
      title: required(d.title, "document title"),
      url: required(d.publicUrl, "document URL"),
      version: d.version,
      sha256: d.sha256,
      treatment: d.treatment,
      material: d.material,
    }) as DeclaredLegalDocument & LegalDocumentLink;
  });
  const contract: ManifestLegalContract = {
    version,
    documentsHash: await sha256Hex(materialInput(documents)),
    links: Object.freeze(documents.map(({ title, url }) => Object.freeze({ title, url }))),
    documents: Object.freeze(documents),
    isCurrent: (receipt) => legalReceiptCurrent(receipt, contract),
  };
  return Object.freeze(contract);
}
