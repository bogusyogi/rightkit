import {
  authenticatedCliDefaultProfileId,
  CLI_PROVIDER_IDS,
  type CliProviderId,
  type CliProviderEligibility,
  type CliProviderCardSnapshot,
  type CliAccountProfile,
  type CliAuthMode,
  type CliTransportKind,
  type HarnessAttestation,
  type HarnessAttestationRow,
  type HarnessIsolationMode,
  type CliDelegationPolicy,
} from "./types/cliProviders.js";
import type { CliAccountProfileView } from "./daemon/config-host.js";
import type { DaemonCliProvider } from "./daemon/cli-providers.js";

export {
  CLI_PROVIDER_IDS,
  authenticatedCliDefaultProfileId,
  type CliProviderId,
  type CliProviderCardSnapshot,
  type CliAccountProfileView,
};

export interface CliProviderDisplay {
  id: CliProviderId;
  displayName: string;
  shortLabel: string;
  loginCommand: string;
  transport: CliTransportKind;
  isolationMode: HarnessIsolationMode;
}

const DISPLAY: Record<string, CliProviderDisplay> = {
  claude: {
    id: "claude",
    displayName: "Claude Code",
    shortLabel: "Claude",
    loginCommand: "claude login",
    transport: "claude_stream_json",
    isolationMode: "exclusive_coderight_gateway",
  },
  antigravity: {
    id: "antigravity",
    displayName: "Antigravity",
    shortLabel: "Antigravity",
    loginCommand: "agy",
    transport: "claude_stream_json",
    isolationMode: "exclusive_coderight_gateway",
  },
  muse: {
    id: "muse",
    displayName: "Muse",
    shortLabel: "Muse",
    loginCommand: "muse login",
    transport: "claude_stream_json",
    isolationMode: "exclusive_coderight_gateway",
  },
};

export function getProviderDisplay(id: CliProviderId): CliProviderDisplay {
  return (
    DISPLAY[id] ?? {
      id,
      displayName: id,
      shortLabel: id,
      loginCommand: `${id} login`,
      transport: "claude_stream_json",
      isolationMode: "exclusive_coderight_gateway",
    }
  );
}

export function listProviderDisplays(): CliProviderDisplay[] {
  return CLI_PROVIDER_IDS.map((id) => getProviderDisplay(id));
}

export type DriverCapabilityState = "supported" | "unsupported" | "unknown";

export interface DriverCapability {
  id: string;
  state: DriverCapabilityState;
  probe: string;
  vendorVersion: string | null;
}

export const CAPABILITY_RESUME = "resume";
export const CAPABILITY_INTERRUPT = "interrupt";
export const CAPABILITY_APPROVALS = "approvals";
export const CAPABILITY_SPEND = "spend";

const CAPABILITY_STATES: ReadonlySet<string> = new Set(["supported", "unsupported", "unknown"]);

function parseCapability(value: unknown): DriverCapability | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const row = value as Record<string, unknown>;
  if (typeof row.id !== "string" || row.id === "") return null;
  if (typeof row.state !== "string" || !CAPABILITY_STATES.has(row.state)) return null;
  return {
    id: row.id,
    state: row.state as DriverCapabilityState,
    probe: typeof row.probe === "string" ? row.probe : "",
    vendorVersion: typeof row.vendorVersion === "string" ? row.vendorVersion : null,
  };
}

export function capabilitiesOf(provider: DaemonCliProvider | undefined): DriverCapability[] | null {
  const raw = (provider as { capabilities?: unknown } | undefined)?.capabilities;
  if (!Array.isArray(raw)) return null;
  return raw.map(parseCapability).filter((row): row is DriverCapability => row !== null);
}

export interface CapabilityControl {
  reported: boolean;
  enabled: boolean;
  state: DriverCapabilityState;
  reason: string | null;
}

function probeNote(row: DriverCapability): string {
  const parts: string[] = [];
  if (row.probe) parts.push(`probe: ${row.probe}`);
  if (row.vendorVersion) parts.push(`vendor version ${row.vendorVersion}`);
  return parts.length > 0 ? ` (${parts.join(", ")})` : "";
}

export function capabilityControl(
  provider: DaemonCliProvider | undefined,
  capabilityId: string,
): CapabilityControl {
  const rows = capabilitiesOf(provider);
  if (rows === null) {
    return { reported: false, enabled: true, state: "unknown", reason: null };
  }
  const name = displayNameForProvider(provider?.providerId ?? "");
  const row = rows.find((candidate) => candidate.id === capabilityId);
  if (!row) {
    return {
      reported: true,
      enabled: false,
      state: "unknown",
      reason: `${name} has not reported ${capabilityId}.`,
    };
  }
  if (row.state === "supported") {
    return { reported: true, enabled: true, state: "supported", reason: null };
  }
  const verb = row.state === "unsupported" ? "does not support" : "could not confirm";
  return {
    reported: true,
    enabled: false,
    state: row.state,
    reason: `${name} ${verb} ${capabilityId}${probeNote(row)}.`,
  };
}

export type ProviderActivationStatus =
  | "native_cli_account"
  | "byok_or_external_api"
  | "unknown"
  | "not_signed_in";

export interface ProviderActivationView {
  id: CliProviderId;
  signedIn: boolean;
  status: ProviderActivationStatus;
  authMode: CliAuthMode;
  profileLabel: string | null;
  accountFingerprint: string | null;
  lastVerifiedAt: string | null;
}

export function activationStatusFor(
  profile: CliAccountProfileView | undefined,
): ProviderActivationStatus {
  if (!profile?.signedIn) return "not_signed_in";
  if (profile.authMode === "native_cli_account") return "native_cli_account";
  if (profile.authMode === "byok_or_external_api") return "byok_or_external_api";
  return "unknown";
}

export function buildProviderActivationViews(
  accounts: CliAccountProfileView[],
): Map<CliProviderId, ProviderActivationView> {
  const map = new Map<CliProviderId, ProviderActivationView>();
  for (const id of CLI_PROVIDER_IDS) {
    const profile = accounts.find((p) => p.providerId === id);
    map.set(id, {
      id,
      signedIn: profile?.signedIn ?? false,
      status: activationStatusFor(profile),
      authMode: (profile?.authMode ?? "unknown") as CliAuthMode,
      profileLabel: profile?.label ?? null,
      accountFingerprint: profile?.accountFingerprint ?? null,
      lastVerifiedAt: profile?.lastVerifiedAt ?? null,
    });
  }
  return map;
}

export interface CliHarnessAttestationRowWire {
  attestationId: string;
  providerId: CliProviderId;
  executableSha256: string;
  binaryVersion: string;
  protocolVersion: string;
  profileHash: string;
  policyHash: string;
  toolSchemaHash: string;
  operatingSystem: string;
  architecture: string;
  isolationMode: HarnessIsolationMode;
  passedProbes: string[];
  failedProbes: string[];
  verifiedAt: string;
}

export function renderHarnessAttestation(
  row: CliHarnessAttestationRowWire,
  now: Date = new Date(),
): HarnessAttestationRow {
  const ageMs = Date.parse(row.verifiedAt) ? now.getTime() - Date.parse(row.verifiedAt) : 0;
  return {
    attestation: row as unknown as HarnessAttestation,
    ageLabel: formatAgeLabel(ageMs),
    qualified: row.failedProbes.length === 0,
  };
}

export function formatAgeLabel(ageMs: number): string {
  if (!Number.isFinite(ageMs) || ageMs < 0) return "just now";
  const seconds = Math.floor(ageMs / 1000);
  if (seconds < 60) return seconds <= 1 ? "just now" : `${seconds} seconds ago`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} minute${minutes === 1 ? "" : "s"} ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} hour${hours === 1 ? "" : "s"} ago`;
  const days = Math.floor(hours / 24);
  return `${days} day${days === 1 ? "" : "s"} ago`;
}

export function shortDigest(sha256: string, chars = 12): string {
  if (!sha256) return "—";
  if (sha256.length <= chars + 2) return sha256;
  return `${sha256.slice(0, chars)}…`;
}

export function computeEligibility(
  activation: ProviderActivationView,
  attestation: HarnessAttestationRow | null,
  isolationMode: HarnessIsolationMode,
): CliProviderEligibility {
  if (activation.status === "byok_or_external_api") {
    return {
      kind: "unqualified",
      reasons: ["BYOK / external-API configuration detected. Sign in via the vendor CLI."],
    };
  }
  if (activation.status === "unknown") {
    return {
      kind: "unqualified",
      reasons: ["Account mode cannot be proven. Refresh the profile or re-authenticate."],
    };
  }
  if (!activation.signedIn) {
    return { kind: "login_required" };
  }
  if (!attestation) {
    return { kind: "harness_verification_required" };
  }
  if (!attestation.qualified) {
    return {
      kind: "unqualified",
      reasons:
        attestation.attestation.failedProbes.length > 0
          ? [`Failed probes: ${attestation.attestation.failedProbes.join(", ")}`]
          : ["Harness attestation failed qualification."],
    };
  }
  if (isolationMode === "native_read_only_compatibility") {
    return { kind: "compatibility_read_only" };
  }
  return { kind: "ready" };
}

export interface BuildSnapshotInput {
  providers: DaemonCliProvider[];
}

export function isDaemonReadyProvider(provider: DaemonCliProvider | undefined): boolean {
  return provider?.auth.launchReady === true && provider.harness.eligibility === "ready";
}

export function isDelegateReadyProvider(provider: DaemonCliProvider | undefined): boolean {
  return (
    isDaemonReadyProvider(provider) && capabilityControl(provider, CAPABILITY_APPROVALS).enabled
  );
}

export function daemonReadyProviderIds(providers: DaemonCliProvider[]): CliProviderId[] {
  return providers.filter(isDelegateReadyProvider).map((provider) => provider.providerId);
}

export function readyOnlyChildPolicy(
  policy: CliDelegationPolicy,
  providers: DaemonCliProvider[],
): CliDelegationPolicy {
  const ready = new Set(daemonReadyProviderIds(providers));
  const allowedChildProviders = policy.allowedChildProviders.filter((id) => ready.has(id));
  return {
    ...policy,
    allowedChildProviders,
    defaultChildProvider:
      policy.defaultChildProvider && ready.has(policy.defaultChildProvider)
        ? policy.defaultChildProvider
        : null,
  };
}

function eligibilityFromDaemon(provider: DaemonCliProvider): CliProviderEligibility {
  switch (provider.harness.eligibility) {
    case "ready":
      return provider.harness.isolationMode === "native_read_only_compatibility"
        ? { kind: "compatibility_read_only" }
        : { kind: "ready" };
    case "version_unsupported":
      return { kind: "version_unsupported" };
    case "unqualified":
      return { kind: "unqualified", reasons: ["Harness qualification failed."] };
    case "harness_verification_required":
      return provider.auth.launchReady
        ? { kind: "harness_verification_required" }
        : provider.auth.state === "unqualified"
          ? { kind: "harness_verification_required" }
          : { kind: "login_required" };
    case "login_required":
      return { kind: "login_required" };
  }
}

export function buildProviderCardSnapshots(input: BuildSnapshotInput): CliProviderCardSnapshot[] {
  const providers = new Map(input.providers.map((provider) => [provider.providerId, provider]));
  const ids = [
    ...new Set([...CLI_PROVIDER_IDS, ...input.providers.map((provider) => provider.providerId)]),
  ];
  return ids.map((id) => {
    const display = getProviderDisplay(id);
    const provider = providers.get(id);
    const profile: CliAccountProfile | null = provider?.auth.launchReady
      ? {
          id: `${id}/${provider.auth.accountLabel ?? "default"}`,
          providerId: id,
          label: provider.auth.accountLabel ?? "default",
          authMode: provider.auth.mode,
          signedIn: true,
          accountFingerprint: null,
          lastVerifiedAt: null,
        }
      : null;
    return {
      providerId: id,
      displayName: display.displayName,
      transportKind: provider?.transport ?? display.transport,
      binaryInstalled: provider?.installed ?? false,
      binaryVersion: provider?.binaryVersion ?? null,
      auth: {
        detectedSignedIn: provider?.auth.detectedSignedIn ?? false,
        launchReady: provider?.auth.launchReady ?? false,
        source: provider?.auth.source ?? "managed_cli",
        state: provider?.auth.state ?? "unavailable",
      },
      profile,
      attestation: null,
      eligibility: provider
        ? eligibilityFromDaemon(provider)
        : { kind: "harness_verification_required" },
      models: (provider?.models.items ?? []).map((model) => ({
        id: model,
        label: model,
        description: provider?.models.source ?? "Native CLI discovery",
      })),
    };
  });
}

export function defaultDelegationPolicy(
  allowedChildProviders: CliProviderId[] = [],
  defaultChildProvider: CliProviderId | null = null,
): CliDelegationPolicy {
  return {
    allowedChildProviders,
    defaultChildProvider,
    permitModelProviderHints: true,
    maxDepth: 2,
    maxParallelChildren: 4,
    maxParallelPerProvider: {},
  };
}

export function isLaunchableProvider(id: CliProviderId): boolean {
  return CLI_PROVIDER_IDS.includes(id);
}

export function displayNameForProvider(id: string): string {
  return DISPLAY[id]?.displayName ?? id;
}

export function shortLabelForProvider(id: string): string {
  return DISPLAY[id]?.shortLabel ?? id;
}

export function defaultProfileId(providerId: CliProviderId): string {
  return authenticatedCliDefaultProfileId(providerId);
}

export type CapabilitySupport = "supported" | "unsupported" | "unknown";

export interface DelegateCapability {
  name: string;
  support: CapabilitySupport;
  probe: string;
}

export interface DelegateCapabilityReport {
  delegate: string;
  vendorVersion: string | null;
  capabilities: DelegateCapability[];
}

export function capabilityDisabledReason(
  report: DelegateCapabilityReport | null | undefined,
  capability: string,
): string | null {
  if (!report) return "Capabilities not reported for this delegate (unknown).";
  const entry = report.capabilities.find((item) => item.name === capability);
  if (!entry) return `${report.delegate} does not report ${capability} (unknown).`;
  if (entry.support === "supported") return null;
  const version = report.vendorVersion ? ` ${report.vendorVersion}` : "";
  return `${report.delegate}${version}: ${capability} is ${entry.support} (${entry.probe}).`;
}
