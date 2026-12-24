import {
  createAcceptanceReceipt,
  needsLegalAcceptance,
} from "@rightkit/legal";
import {
  acceptanceDeclaration,
  isCanonicalUtcTimestamp,
  type LegalManifest,
} from "@rightkit/legal/browser";
import type {
  HistoricalLegalReceipt,
  LegalAcceptanceRecord,
  SettingsBackend,
  SettingsSnapshot,
  SettingsValues,
} from "@rightkit/onboarding";
import type { Settings } from "@rightkit/document-core/settings/settings";
import { logError } from "@rightkit/document-core/state/diagnostics";

/** The host's generated acceptance contract (src/generated/legal-contract.json in the host). */
export interface LegalContract {
  acceptanceVersion: string;
  materialSha256: string;
  [key: string]: unknown;
}

// Set once by the host at startup (configureLegal): a published package cannot import files of the app that installs it.
// ES module exports are live bindings, so every importer sees the configured values.
let legalManifest: LegalManifest;
export let REQUIRED_LEGAL_ACCEPTANCE_VERSION: string;
export let LEGAL_MATERIAL_SHA256: string;

/** The document set the gate declares to the native receipt service (id, role, version, sha256,
 *  treatment, material, in manifest order). Set by configureLegal. */
export let LEGAL_RECEIPT_DOCUMENTS: ReturnType<typeof acceptanceDeclaration>["documents"] = [];

// The manifest's suite-wide document titles ("Right Suite Desktop License v1.0
// Ownership Notice") are too long for the gate's compact document list — these
// three roles get a short display title instead. product_schedule and
// privacy_notice already carry the host app-specific titles in the manifest
// ("the host app Product Schedule" / "the host app Privacy Notice"), so those pass
// through unchanged.
const GATE_DOCUMENT_SHORT_TITLES: Partial<Record<string, string>> = {
  license: "License",
  eula: "End User License Agreement",
  acceptable_use: "Acceptable Use Policy",
};

/**
 * The checkout-role documents shown on the first-run/re-acceptance gate: every
 * manifest document EXCEPT third_party_notices (a build-provenance appendix —
 * not something a user agrees to at first run). Titles/URLs are sourced from
 * legal-manifest.json, never hardcoded, so a publicUrl change (e.g. VR's
 * privacy_notice lives at /privacy/, not /legal/privacy/) or a title change
 * propagates automatically instead of drifting out of sync with the gate.
 */
export interface LegalGateDocumentLink {
  title: string;
  url: string;
  /** The document's file in the host's legal folder. */
  path: string;
}

function manifestLinks(
  shortTitles: Partial<Record<string, string>>,
  excludeRoles: string[] = [],
): LegalGateDocumentLink[] {
  return legalManifest.documents
    .filter((document) => !excludeRoles.includes(document.role))
    .flatMap((document) =>
      document.publicUrl === undefined
        ? []
        : [{ title: shortTitles[document.role] ?? document.title, url: document.publicUrl, path: document.path }],
    );
}

export let LEGAL_GATE_DOCUMENTS: LegalGateDocumentLink[] = [];

/** Permanent legal links in Settings → About: every manifest document, with About's short names. */
export let LEGAL_ABOUT_LINKS: LegalGateDocumentLink[] = [];

let legalTexts: Record<string, string> = {};
const fileName = (path: string) => path.split("/").pop() ?? path;

/** The bundled copy of a shipped legal document (offline, exactly what was hashed); "" when the host bundled none. */
export function legalDocumentText(file: string): string {
  return legalTexts[fileName(file)] ?? "";
}

/** The gate's documents with their bundled text, so each link opens inline, offline, as the exact text agreed to. */
export function legalGateTexts(): { title: string; url: string; content: string; contentFormat: "markdown" }[] {
  return LEGAL_GATE_DOCUMENTS.map(({ title, url, path }) => ({ title, url, content: legalDocumentText(path), contentFormat: "markdown" }));
}

/**
 * The gate's decline action. Declining quits the app, and the gate stays in front until the process is gone,
 * so no unaccepted UI is reachable: when `quit` fails, `onQuitFailed` records it and `exit` ends the process.
 */
export function quitOrExit({ quit, onQuitFailed, exit }: {
  quit: () => Promise<unknown>;
  onQuitFailed: () => void | Promise<unknown>;
  exit: () => Promise<unknown>;
}): () => Promise<void> {
  return async () => {
    try {
      await quit();
    } catch {
      // Recording the failure must not stop the exit.
      try {
        await onQuitFailed();
      } catch { /* the exit below still runs */ }
      await exit();
    }
  };
}

/**
 * The host hands over its legal/legal-manifest.json and src/generated/legal-contract.json once at startup, and,
 * to show the documents inside the gate, their bundled texts keyed by file path or name.
 */
export function configureLegal({ manifest, contract, texts = {} }: { manifest: unknown; contract: LegalContract; texts?: Record<string, string> }): void {
  const m = manifest as LegalManifest | null;
  if (!m || !Array.isArray(m.documents)) throw new TypeError("configureLegal: a legal manifest with documents is required");
  if (typeof contract?.acceptanceVersion !== "string" || typeof contract?.materialSha256 !== "string") {
    throw new TypeError("configureLegal: the contract needs acceptanceVersion and materialSha256 strings");
  }
  legalManifest = m;
  legalTexts = Object.fromEntries(Object.entries(texts).map(([path, text]) => [fileName(path), text]));
  REQUIRED_LEGAL_ACCEPTANCE_VERSION = contract.acceptanceVersion;
  LEGAL_MATERIAL_SHA256 = contract.materialSha256;
  LEGAL_RECEIPT_DOCUMENTS = acceptanceDeclaration(m).documents;
  LEGAL_GATE_DOCUMENTS = manifestLinks(GATE_DOCUMENT_SHORT_TITLES, ["third_party_notices"]);
  LEGAL_ABOUT_LINKS = manifestLinks({
    license: "Ownership Notice",
    eula: "EULA",
    acceptable_use: "Acceptable Use",
    product_schedule: "Product Schedule",
    privacy_notice: "Privacy",
    third_party_notices: "Third-party Notices",
  });
}

/** True once `configureLegal` has run with a manifest and contract. Until then the gate has nothing to
 *  show or check, and the workspace must not open (`AppRoot` fails closed). */
export function legalConfigured(): boolean {
  return legalManifest !== undefined && typeof REQUIRED_LEGAL_ACCEPTANCE_VERSION === "string" && typeof LEGAL_MATERIAL_SHA256 === "string";
}

/** Onboarding's `isAccepted`: a stored record is current when its version, material hash and
 *  acceptance time match the configured contract. A historical receipt (one carrying `current`) is not. */
export function legalRecordCurrent(
  record: LegalAcceptanceRecord | HistoricalLegalReceipt | null | undefined,
): record is LegalAcceptanceRecord {
  return (
    !!record &&
    !("current" in record) &&
    record.version === REQUIRED_LEGAL_ACCEPTANCE_VERSION &&
    record.documentsHash === LEGAL_MATERIAL_SHA256 &&
    isCanonicalUtcTimestamp(record.acceptedAt)
  );
}

const ONBOARDING_STORE_KEY = "vr.onboarding.v1";

/**
 * Backing store for onboarding's own progress record (`onboarding.state`). The legal receipt is NOT
 * kept here: the native receipt service owns it and it reaches onboarding through `legalReceipt`.
 * A storage failure throws so the gate surfaces it instead of silently dropping progress.
 */
export function createOnboardingSettingsBackend(): SettingsBackend {
  let revision = 0;
  const read = (): SettingsValues => {
    const raw = localStorage.getItem(ONBOARDING_STORE_KEY);
    if (!raw) return {};
    let parsed: unknown;
    try {
      parsed = JSON.parse(raw);
    } catch {
      logError("onboarding:progress-unreadable");
      return {};
    }
    return typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)
      ? (parsed as SettingsValues)
      : {};
  };
  const snapshot = (values: SettingsValues): SettingsSnapshot => ({ values, revision });
  return {
    async load() {
      return snapshot(read());
    },
    async patch(patch) {
      const values = { ...read(), ...patch };
      localStorage.setItem(ONBOARDING_STORE_KEY, JSON.stringify(values));
      revision += 1;
      return snapshot(values);
    },
  };
}
