import type { DaemonConfig, ExecutionNetworkDefault } from "../types.js";
import { requestDaemonApi } from "../generated/daemon-openapi.js";
import { isTauriHost } from "./messages-stream-readiness.js";
import { QA_BUILD } from "../../qaBuild.js";
import { commands } from "../../host/commands.js";

export interface SaveExecutionNetworkProfileRequest {
  name?: string;
  default?: ExecutionNetworkDefault;
  allowHosts?: string[];
  allowPrivateNetworks?: boolean;
  denyPrivateNetworks?: boolean;
}

export interface ProviderKeyStatus {
  provider: string;
  configured: boolean;
  path: string;
  source: "env" | "keychain" | "file" | "missing";
}

export interface CliAccountProfileView {
  providerId: string;
  profileId: string;
  label: string;
  signedIn: boolean;
  authMode: "native_cli_account" | "byok_or_external_api" | "unknown";
  accountFingerprint: string | null;
  lastVerifiedAt: string | null;
}
export interface Attachment {
  type: "image";
  data: string;
  mimeType: string;
  id: string;
  filename?: string;
  sizeBytes?: number;
}

export const DAEMON_CONFIG_KEY = "coderight.daemon";

/**
 * The build-time daemon URL and token: a dev-server / QA convenience. A release bundle reads
 * neither (both conditions are compile-time constants, so the branch is dead-code-eliminated).
 */
export function daemonConfigFromEnv(): DaemonConfig | null {
  const fromEnv =
    isTauriHost() || !(import.meta.env?.DEV || QA_BUILD)
      ? undefined
      : (import.meta.env?.VITE_RIGHTKIT_DAEMON_URL as string | undefined);
  if (!fromEnv) return null;
  return {
    url: fromEnv,
    token: (import.meta.env?.VITE_RIGHTKIT_DAEMON_TOKEN as string | undefined) ?? "",
  };
}

export async function startDaemon(): Promise<DaemonConfig> {
  const info = await commands.start_daemon();
  return { url: info.url, token: info.token };
}

export async function restartDaemon(): Promise<DaemonConfig> {
  const info = await commands.restart_daemon();
  return { url: info.url, token: info.token };
}

export async function getProviderKeyStatus(
  config: DaemonConfig,
  provider = "openrouter",
): Promise<ProviderKeyStatus> {
  return requestDaemonApi<ProviderKeyStatus>(config, "getProviderKeysByProvider", {
    pathParams: { provider },
  });
}

export async function saveProviderKey(
  config: DaemonConfig,
  provider: string,
  apiKey: string,
): Promise<ProviderKeyStatus> {
  return requestDaemonApi<ProviderKeyStatus, { apiKey: string }>(
    config,
    "putProviderKeysByProvider",
    {
      pathParams: { provider },
      body: { apiKey },
    },
  );
}

export async function removeProviderKey(
  config: DaemonConfig,
  provider: string,
): Promise<ProviderKeyStatus> {
  return requestDaemonApi<ProviderKeyStatus>(config, "deleteProviderKeysByProvider", {
    pathParams: { provider },
  });
}

export async function listCliAccountProfiles(provider: string): Promise<CliAccountProfileView[]> {
  return commands.list_cli_account_profiles({ provider });
}

export async function loginCliProvider(
  provider: string,
  label = "default",
): Promise<{
  providerId: string;
  profileId: string;
  status: "started" | "signed_in" | "failed";
  observedAt: string;
}> {
  return commands.login_cli_provider({ provider, label });
}
export async function getSystemUsername(): Promise<string> {
  return commands.get_username();
}

export async function getGitBranches(
  workspaceRoot: string,
): Promise<{ current: string; branches: string[] }> {
  return commands.get_git_branches({ workspaceRoot });
}

export async function switchGitBranch(
  workspaceRoot: string,
  branch: string,
  allowDirty = false,
): Promise<{
  switched: boolean;
  dirty: boolean;
  current: string;
  branches: string[];
  message: string;
}> {
  return commands.switch_git_branch({ workspaceRoot, branch, allowDirty });
}
