import { acceptanceDeclaration, materialAcceptanceDigestAsync } from "@rightkit/legal/browser";
import type { LegalEligibilityBasis, LegalManifest } from "@rightkit/legal";
import { createNativeLegalReceiptPort, type LegalAcceptanceRecord } from "@rightkit/onboarding";
import { invoke } from "../host/tauriHost.js";
import { create } from "zustand";
let hostManifest: LegalManifest | null = null;

/**
 * The host app's bundled legal/legal-manifest.json. A published package cannot import a file of the app that installs it,
 * so the host hands its manifest over once at startup, before the legal gate renders.
 */
export function configureLegalManifest(manifest: unknown): void {
  const m = manifest as LegalManifest | null;
  if (!m || typeof m.acceptanceVersion !== "string" || !Array.isArray(m.documents)) {
    throw new TypeError("configureLegalManifest: a legal manifest with acceptanceVersion and documents is required");
  }
  hostManifest = m;
}

/** The host's legal manifest; throws until configureLegalManifest() has run. */
export function getLegalManifest(): LegalManifest {
  if (!hostManifest) throw new Error("@rightkit/agent-ui-core: the host must call configureLegalManifest(manifest) at startup");
  return hostManifest;
}

/** The manifest's own acceptanceVersion: a material change re-prompts. */
export const requiredLegalAcceptanceVersion = (): string => getLegalManifest().acceptanceVersion;

export type { LegalAcceptanceRecord, LegalEligibilityBasis };

const receiptPort = createNativeLegalReceiptPort({ invoke });

export interface LegalStoreState {
  status: "loading" | "stalled" | "ready";
  receipt: LegalAcceptanceRecord | null;
  load: () => Promise<void>;
  retry: () => Promise<void>;
  accept: (basis: LegalEligibilityBasis) => Promise<void>;
}

const RECEIPT_READ_LIMIT_MS = 10_000;

export const useLegalStore = create<LegalStoreState>((set, get) => ({
  status: "loading",
  receipt: null,
  error: null,
  async load() {
    const limit = setTimeout(() => {
      if (get().status === "loading") set({ status: "stalled" });
    }, RECEIPT_READ_LIMIT_MS);
    try {
      const value = await receiptPort.read();
      // A historical receipt (`{ record, current: false }`) is superseded and never satisfies the gate.
      const receipt = value !== null && typeof value === "object" && "current" in value && value.current === false ? null : (value as LegalAcceptanceRecord | null);
      set({ status: "ready", receipt });
    } catch {
      set({ status: "ready", receipt: null });
    } finally {
      clearTimeout(limit);
    }
  },
  async retry() {
    set({ status: "loading" });
    await get().load();
  },
  async accept(basis) {
    const receipt = await receiptPort.create?.({
      version: getLegalManifest().acceptanceVersion,
      documentsHash: await materialAcceptanceDigestAsync(getLegalManifest()),
      documents: acceptanceDeclaration(getLegalManifest()).documents,
      eligibilityBasis: basis,
      surface: "first_run",
    });
    set({ receipt: receipt ?? null });
  },
}));

if (typeof window !== "undefined") {
  window.addEventListener("focus", () => {
    if (useLegalStore.getState().receipt === null) void useLegalStore.getState().load();
  });
}
