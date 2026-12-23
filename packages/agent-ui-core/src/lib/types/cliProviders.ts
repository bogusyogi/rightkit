export type CliProviderId = string;

export const CLI_PROVIDER_IDS: CliProviderId[] = [
  "claude",
];

export type CliAuthMode =
  | "native_cli_account"
  | "byok_or_external_api"
  | "unknown";

export type CliProviderAuthSource = "ambient_cli" | "managed_cli";
export type CliProviderAuthState =
  | "unavailable"
  | "needs_auth"
  | "ambient_authenticated"
  | "configured"
  | "unqualified";

export type CliBindingStatus =
  | "unconfigured"
  | "login_required"
  | "account_ready"
  | "harness_verification_required"
  | "ready"
  | "starting"
  | "connected"
  | "running"
  | "waiting_for_approval"
  | "waiting_for_child"
  | "resuming"
  | "recovery_required"
  | "interrupted"
  | "completed"
  | "failed";

export type CliTransportKind =
  | "claude_stream_json";

export type HarnessIsolationMode = "exclusive_coderight_gateway" | "native_read_only_compatibility";

export type ResumeStrategy =
  | "in_process_session"
  | "protocol_load_by_id"
  | "process_restart_with_resume_flag";

export type CliProviderEligibility =
  | { kind: "ready" }
  | { kind: "compatibility_read_only" }
  | { kind: "login_required" }
  | { kind: "harness_verification_required" }
  | { kind: "version_unsupported" }
  | { kind: "unqualified"; reasons: string[] };

export interface CliAccountProfile {
  id: string;
  providerId: CliProviderId;
  label: string;
  managedHome?: string;
  authMode: CliAuthMode;
  signedIn: boolean;
  accountFingerprint: string | null;
  lastVerifiedAt: string | null;
}

export interface HarnessAttestation {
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
  isolationMode: HarnessIsolationMode;
  passedProbes: string[];
  failedProbes: string[];
  verifiedAt: string;
}

export interface HarnessAttestationRow {
  attestation: HarnessAttestation;
  ageLabel: string | null;
  qualified: boolean;
}

export interface CliDelegationPolicy {
  allowedChildProviders: CliProviderId[];
  defaultChildProvider: CliProviderId | null;
  permitModelProviderHints: boolean;
  maxDepth: number;
  maxParallelChildren: number;
  maxParallelPerProvider: Record<string, number>;
}

export interface CliModelEntry {
  id: string;
  label: string;
  description: string;
}

export interface CliProviderCardSnapshot {
  providerId: CliProviderId;
  displayName: string;
  transportKind: CliTransportKind;
  binaryInstalled: boolean;
  binaryVersion: string | null;
  auth: {
    detectedSignedIn: boolean;
    launchReady: boolean;
    source: CliProviderAuthSource;
    state: CliProviderAuthState;
  };
  profile: CliAccountProfile | null;
  attestation: HarnessAttestationRow | null;
  eligibility: CliProviderEligibility;
  models: CliModelEntry[];
}

export type SpawnRuntimeKind =
  | { kind: "coderight_native"; modelId: string }
  | {
      kind: "authenticated_cli";
      providerId: CliProviderId;
      modelId: string | null;
      accountProfileId: string;
    };

export function isAuthenticatedCli(
  runtime: SpawnRuntimeKind,
): runtime is Extract<SpawnRuntimeKind, { kind: "authenticated_cli" }> {
  return runtime.kind === "authenticated_cli";
}

export function authenticatedCliDefaultProfileId(providerId: CliProviderId): string {
  return `${providerId}/default`;
}
