export type CliProviderId = string;

export const CLI_PROVIDER_IDS: CliProviderId[] = [
  "claude",
];

export type CliAuthMode =
  | "native_cli_account"
  | "byok_or_external_api"
  | "unknown";

export type CliTransportKind =
  | "claude_stream_json"
  | "codex_app_server"
  | "acp"
  | "resumable_ndjson";

// Wire shapes of the `/cli-providers` routes and the delegation policy, as the server's response
// schemas name them. The generated daemon client does not declare them yet.
export interface CliAccountProfile {
  id: string;
  provider_id: CliProviderId;
  label: string;
  managed_home: string;
  auth_mode: CliAuthMode;
  signed_in: boolean;
  account_fingerprint?: string | null;
  last_verified_at?: string | null;
}

export interface CliProviderCardAuth {
  mode: CliAuthMode;
  signedIn: boolean;
  detectedSignedIn: boolean;
  launchReady: boolean;
  source: string;
  state: string;
  accountLabel?: string | null;
}

export interface CliProviderCardHarness {
  eligibility: string;
  attestationId?: string | null;
  isolationMode?: string;
  reason?: string;
}

export interface CliProviderCardModels {
  available: boolean;
  source: string | null;
  items: string[];
}

export interface CliProviderCard {
  providerId: CliProviderId;
  displayName: string;
  installed: boolean;
  executable: string | null;
  binaryVersion: string | null;
  executableSha256: string | null;
  transport: CliTransportKind;
  auth: CliProviderCardAuth;
  harness: CliProviderCardHarness;
  models: CliProviderCardModels;
  repairActions: string[];
  unavailable?: boolean;
  timedOut?: boolean;
}

export interface CliProviderList {
  providers: CliProviderCard[];
}

export interface CliHarnessAttestation {
  id: string;
  providerId: CliProviderId;
  executableSha256: string;
  binaryVersion: string;
  protocolVersion: string;
  profileHash: string;
  policyHash: string;
  toolSchemaHash: string;
  operatingSystem: string;
  architecture: string;
  isolationMode: string;
  passedProbes: string[];
  failedProbes: string[];
  verifiedAt: string;
}

export interface CliRuntimeSelection {
  kind: "provider" | "profile" | "inherit_root" | "native_fallback";
  provider_id?: CliProviderId;
  profile_label?: string;
}

export interface CliDelegationPolicy {
  allowedChildProviders: CliProviderId[];
  defaultChildProvider?: CliProviderId | null;
  roleRoutes: Record<string, CliRuntimeSelection>;
  permitModelProviderHints: boolean;
  maxDepth: number;
  maxParallelChildren: number;
  maxParallelPerProvider: Record<string, number>;
}

/** The gateway mode is `exclusive_<host slug>_gateway`. */
export type HarnessIsolationMode = `exclusive_${string}_gateway` | "native_read_only_compatibility";

export type CliProviderEligibility =
  | { kind: "ready" }
  | { kind: "compatibility_read_only" }
  | { kind: "login_required" }
  | { kind: "harness_verification_required" }
  | { kind: "version_unsupported" }
  | { kind: "unqualified"; reasons: string[] };

export interface HarnessAttestationRow {
  attestation: CliHarnessAttestation;
  ageLabel: string | null;
  qualified: boolean;
}

export interface CliProviderCardSnapshot {
  providerId: CliProviderId;
  displayName: string;
  transportKind: CliProviderCard["transport"];
  binaryInstalled: boolean;
  binaryVersion: string | null;
  auth: Pick<CliProviderCardAuth, "detectedSignedIn" | "launchReady" | "source" | "state">;
  attestation: HarnessAttestationRow | null;
  eligibility: CliProviderEligibility;
  models: CliProviderCardModels["items"];
}

export function authenticatedCliDefaultProfileId(providerId: CliProviderId): string {
  return `${providerId}/default`;
}
