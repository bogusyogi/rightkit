export interface HealthResponse {
  ok: boolean;
  service: string;
  version: string;
  contractVersion: number;
  protocolVersion: number;
}

export type DiagnosticsStatus = "pass" | "warn" | "block";

export interface DiagnosticsCheck {
  id: string;
  label: string;
  status: DiagnosticsStatus;
  detail: string;
  fix: string;
}

export interface DiagnosticsReport {
  verdict: DiagnosticsStatus;
  checks: DiagnosticsCheck[];
}

export type CoreSandboxTier = "landlock-seccomp" | "landlock" | "none";

export interface CoreSandboxSettings {
  workspaceRoot: string;
  storePath: string;
  tier: CoreSandboxTier;
  workspaceTier?: CoreSandboxTier | null;
  operatorTier?: CoreSandboxTier | null;
  operatorValid?: boolean;
  workspaceValid?: boolean;
  source: "workspace" | "environment" | "default" | string;
  allowedTiers: CoreSandboxTier[];
}

export interface SupportBundle {
  bundleId: string;
  fileName: string;
  byteLength: number;
  crashReports: number;
  nativeArtifacts: number;
  logEvents: number;
  downloadUrl: string;
}

export interface SupportBundleDownload {
  fileName: string;
  contentType: "application/zip";
  contentBase64: string;
}
