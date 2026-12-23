import { useCallback, useEffect, useState } from "react";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

export type ContextState = "available" | "advertised" | "degraded" | "unavailable";

export type ContextComponent = { name: string; state: ContextState; reason?: string };

export type ResourceMetrics = {
  membraneBinding?: {
    bound?: boolean;
    mode?: string;
    serviceId?: string;
    installationId?: string;
    cortexStoreId?: string;
    releaseGeneration?: string;
    startupGeneration?: number;
    runtimeOrigin?: string;
    subsystems?: string[];
    note?: string;
  };
  daemon?: { rssBytes?: number };
  turnLatency?: { available?: boolean; samples?: number; p95Ms?: number | null };
  roundTripsPerTask?: { available?: boolean; tasks?: number; total?: number };
  membraneEvidence?: {
    h4?: { toolSchemaObservations?: number; proceduralAssetObservations?: number };
    h8?: { remainingContextCeilings?: unknown[] };
  };
};

export type HubSection = {
  state?: string;
  reason?: string;
  items?: Array<Record<string, unknown>>;
  observedAtUnixMs?: number;
  cacheAgeMs?: number;
};

export type HubSnapshot = {
  observedAtUnixMs?: number;
  sections?: Record<string, HubSection>;
  membraneState?: string;
  subsystems?: Record<string, { state?: string; reason?: string }>;
  admission?: {
    decisionsTotal?: number;
    omissionsTotal?: number;
    budgetPressureTotal?: number;
    lastPullStatus?: string;
    lastPullReason?: string;
  };
};

export type ContextStatusResponse = {
  state?: string;
  reason?: string;
  snapshot?: HubSnapshot;
};

export type AdaptStatus = {
  contract?: string;
  qualified?: boolean;
  lanes?: {
    review?: { pending_count?: number; reason?: string };
    insights?: { workload?: string; coverage_windows_seen?: number; reason?: string };
    admission?: { reachable?: boolean; owner?: string };
  };
  observed_at_ms?: number;
};

export type PreferenceManifest = {
  schema_version: string;
  records: unknown[];
  manifest_sha256: string;
  installation_id?: string;
  canonical_pool_sha256?: string;
};

export type AdaptAdmissionReceipt = {
  manifest: PreferenceManifest;
  manifestPath: string;
  statusFingerprint: string;
  sourceIdentity: string;
};

export function preferenceManifest(value: Record<string, unknown>): PreferenceManifest | null {
  return typeof value.schema_version === "string" &&
    Array.isArray(value.records) &&
    typeof value.manifest_sha256 === "string"
    ? (value as unknown as PreferenceManifest)
    : null;
}

export function adaptStatusFingerprint(status: AdaptStatus | null): string {
  return JSON.stringify({
    qualified: status?.qualified ?? null,
    reachable: status?.lanes?.admission?.reachable ?? null,
  });
}

export function validateApplyResponse(payload: Record<string, unknown>): void {
  const response = payload.response;
  if (!response || typeof response !== "object" || Array.isArray(response)) {
    throw new Error("Apply response omitted ApplyResponse");
  }
  const apply = response as Record<string, unknown>;
  if (apply.valid !== true) {
    const errors = Array.isArray(apply.errors) ? apply.errors.join("; ") : "manifest rejected";
    throw new Error(errors);
  }
  const accepted = apply.accepted_record_ids;
  if (!Array.isArray(accepted)) throw new Error("Apply response omitted accepted_record_ids");
  if (accepted.length > 0 && !payload.cortex_receipt) {
    throw new Error("Apply response omitted Cortex admission receipt");
  }
}

const SUBSYSTEMS = ["pull", "cortex", "blueprint", "ledger", "adapt"] as const;

/** Which context subsystems the binding advertises; none when the binding is absent. */
export function componentRows(metrics: ResourceMetrics | null): ContextComponent[] {
  const binding = metrics?.membraneBinding;
  if (!binding?.bound) {
    return SUBSYSTEMS.map((name) => ({ name, state: "unavailable", reason: binding?.note }));
  }
  const advertised = new Set(binding.subsystems ?? []);
  return SUBSYSTEMS.map((name) => ({ name, state: advertised.has(name) ? "advertised" : "unavailable" }));
}

/** The overall state the recorded binding evidence supports. */
export function contextEvidenceState(metrics: ResourceMetrics | null): ContextState {
  if (!metrics?.membraneBinding?.bound) return "unavailable";
  const rows = componentRows(metrics);
  if (rows.some((row) => row.state === "unavailable" || row.state === "degraded")) return "degraded";
  return rows.some((row) => row.state === "advertised") ? "advertised" : "available";
}

/** Context metrics and the review, adjudicate, apply sequence for proposed preference content. */
export function useContextAdmission(config: DaemonConfig | null) {
  const [metrics, setMetrics] = useState<ResourceMetrics | null>(null);
  const [hubStatus, setHubStatus] = useState<ContextStatusResponse | null>(null);
  const [adaptStatus, setAdaptStatus] = useState<AdaptStatus | null>(null);
  const [adaptResult, setAdaptResult] = useState<Record<string, unknown> | null>(null);
  const [lastAdaptOperation, setLastAdaptOperation] = useState<string | null>(null);
  const [reviewManifest, setReviewManifest] = useState<PreferenceManifest | null>(null);
  const [admissionReceipt, setAdmissionReceipt] = useState<AdaptAdmissionReceipt | null>(null);
  const [adaptError, setAdaptError] = useState<string | null>(null);
  const [adaptBusy, setAdaptBusy] = useState<string | null>(null);
  const [reviewInput, setReviewInput] = useState("");
  const [reviewInstallation, setReviewInstallation] = useState("");
  const [reviewCreatedAt, setReviewCreatedAt] = useState("");
  const [reviewPoolHash, setReviewPoolHash] = useState("");
  const [adjudicateManifest, setAdjudicateManifest] = useState("");
  const [adjudicateDecisions, setAdjudicateDecisions] = useState("");
  const [adjudicateValidatedAt, setAdjudicateValidatedAt] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);

  const load = useCallback(async () => {
    if (!config) {
      setMetrics(null);
      setError("Daemon connection is unavailable");
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const headers = config.token ? { authorization: `Bearer ${config.token}` } : undefined;
      const [metricsResponse, statusResponse] = await Promise.all([
        fetch(`${config.url.replace(/\/+$/, "")}/runtime/resource-metrics`, { headers }),
        fetch(`${config.url.replace(/\/+$/, "")}/runtime/context/status`, { headers }),
      ]);
      if (!metricsResponse.ok)
        throw new Error(`Resource metrics returned ${metricsResponse.status}`);
      setMetrics((await metricsResponse.json()) as ResourceMetrics);
      setHubStatus(
        statusResponse.ok
          ? ((await statusResponse.json()) as ContextStatusResponse)
          : { state: "unavailable", reason: `Context status returned ${statusResponse.status}` },
      );
      const adaptResponse = await fetch(
        `${config.url.replace(/\/+$/, "")}/runtime/context/adapt/status?scope=global`,
        { headers },
      );
      setAdaptStatus(adaptResponse.ok ? ((await adaptResponse.json()) as AdaptStatus) : null);
    } catch (reason) {
      setMetrics(null);
      setError(reason instanceof Error ? reason.message : "Resource metrics unavailable");
    } finally {
      setLoading(false);
    }
  }, [config]);

  const runAdapt = useCallback(
    async (operation: string, path: string, body: Record<string, unknown>) => {
      if (!config) return;
      setAdaptBusy(operation);
      setAdaptError(null);
      try {
        const response = await fetch(`${config.url.replace(/\/+$/, "")}${path}`, {
          method: "POST",
          headers: {
            "content-type": "application/json",
            ...(config.token ? { authorization: `Bearer ${config.token}` } : {}),
          },
          body: JSON.stringify(body),
        });
        const payload = (await response.json()) as Record<string, unknown>;
        if (!response.ok)
          throw new Error(String(payload.reason ?? payload.error ?? response.status));
        if (payload.ok === false || payload.error) {
          throw new Error(String(payload.reason ?? payload.error ?? "Adapt operation rejected"));
        }
        const manifest = preferenceManifest(payload);
        if ((operation === "review" || operation === "adjudicate") && !manifest) {
          throw new Error("Adapt response omitted PreferenceManifestV1");
        }
        if (operation === "apply") validateApplyResponse(payload);
        if (operation === "review" && manifest) {
          if (manifest.installation_id && manifest.installation_id !== reviewInstallation) {
            throw new Error("Reviewed manifest installation does not match source identity");
          }
          if (
            reviewPoolHash &&
            manifest.canonical_pool_sha256 &&
            manifest.canonical_pool_sha256 !== reviewPoolHash
          ) {
            throw new Error("Reviewed manifest pool hash does not match source identity");
          }
          setReviewManifest(manifest);
          setAdmissionReceipt(null);
        }
        if (operation === "adjudicate" && manifest) {
          if (!reviewManifest || manifest.manifest_sha256 !== reviewManifest.manifest_sha256) {
            throw new Error("Adjudication response is not the reviewed manifest");
          }
          setAdmissionReceipt({
            manifest,
            manifestPath: adjudicateManifest,
            statusFingerprint: adaptStatusFingerprint(adaptStatus),
            sourceIdentity: `${reviewInstallation}\u0000${reviewPoolHash}`,
          });
        }
        setAdaptResult(payload);
        setLastAdaptOperation(operation);
      } catch (reason) {
        setAdaptError(reason instanceof Error ? reason.message : "Adapt operation failed");
      } finally {
        setAdaptBusy(null);
      }
    },
    [adaptStatus, adjudicateManifest, config, reviewInstallation, reviewManifest, reviewPoolHash],
  );

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    const fingerprint = adaptStatusFingerprint(adaptStatus);
    setAdmissionReceipt((receipt) =>
      receipt && receipt.statusFingerprint === fingerprint ? receipt : null,
    );
  }, [adaptStatus]);

  const canReview = adaptBusy === null && Boolean(reviewInput && reviewInstallation && reviewCreatedAt);
  const canAdjudicate =
    adaptBusy === null && Boolean(reviewManifest && adjudicateDecisions && adjudicateValidatedAt);
  const canApply =
    adaptBusy === null &&
    lastAdaptOperation === "adjudicate" &&
    admissionReceipt !== null &&
    admissionReceipt.statusFingerprint === adaptStatusFingerprint(adaptStatus) &&
    admissionReceipt.sourceIdentity === `${reviewInstallation}\u0000${reviewPoolHash}`;

  /** A changed review input invalidates the reviewed manifest and its receipt. */
  const clearReview = () => {
    setReviewManifest(null);
    setAdmissionReceipt(null);
  };
  /** A changed decision input invalidates the receipt. */
  const clearReceipt = () => setAdmissionReceipt(null);

  const review = () =>
    runAdapt("review", "/runtime/context/adapt/review-taste", {
      input: reviewInput,
      installationId: reviewInstallation,
      canonicalPoolSha256: reviewPoolHash || null,
      createdAt: reviewCreatedAt,
    });
  const adjudicate = () =>
    runAdapt("adjudicate", "/runtime/context/adapt/adjudicate-taste", {
      manifest: adjudicateManifest || null,
      manifestValue: reviewManifest,
      decisions: adjudicateDecisions,
      validatedAt: adjudicateValidatedAt,
    });
  const apply = () =>
    runAdapt("apply", "/runtime/context/adapt/apply-taste", {
      manifest: admissionReceipt?.manifestPath || null,
      manifestValue: admissionReceipt?.manifest,
      dryRun: false,
    });

  return {
    metrics, hubStatus, adaptStatus, adaptResult, lastAdaptOperation, adaptError, adaptBusy, loading, error, load,
    reviewManifest, admissionReceipt,
    reviewInput, setReviewInput,
    reviewInstallation, setReviewInstallation,
    reviewCreatedAt, setReviewCreatedAt,
    reviewPoolHash, setReviewPoolHash,
    adjudicateManifest, setAdjudicateManifest,
    adjudicateDecisions, setAdjudicateDecisions,
    adjudicateValidatedAt, setAdjudicateValidatedAt,
    canReview, canAdjudicate, canApply, clearReview, clearReceipt, review, adjudicate, apply,
  } as const;
}
