import type {
  DaemonConfig,
  SkillItem,
  SkillListResponse,
  SkillSaveResponse,
} from "../types.js";
import { requestDaemonApi } from "../generated/daemon-openapi.js";

export interface MarketplaceSkillInstallRequest {
  slug: string;
  content: string;
  name?: string;
  description?: string;
  trigger?: string;
  enabled?: boolean;
  category?: "tool" | "behavioral";
  priority?: number;
  tags?: string[];
}

export interface MarketplaceSkillUpdateRequest {
  content: string;
  expectedFingerprint: string;
  enabled?: boolean;
}

export interface McpRegistrySearchResult {
  servers: McpRegistryServer[];
  nextCursor?: string | null;
  count?: number;
}

export interface McpRegistryServer {
  name: string;
  description: string;
  title?: string;
  version?: string;
  packages: McpRegistryPackage[];
  remotes: McpRegistryRemote[];
  repository?: { url?: string; source?: string };
}

export interface McpRegistryPackage {
  registryType: string;
  identifier: string;
  version?: string;
  environmentVariables: McpRegistryEnvironmentVariable[];
}

export interface McpRegistryRemote {
  type: string;
  url: string;
  headers: McpRegistryHeader[];
}

export interface McpRegistryEnvironmentVariable {
  name: string;
  description?: string;
  isRequired?: boolean;
  isSecret?: boolean;
}

export interface McpRegistryHeader {
  name: string;
  description?: string;
  value?: string;
  isRequired?: boolean;
  isSecret?: boolean;
}

export interface ConfiguredMcpServerProjection {
  name: string;
  args?: string[];
  url?: string;
  agent?: "claude" | "codex";
}

export interface CommunitySkillResult {
  id: string;
  name: string;
  skillId: string;
  installs: number;
  source: string;
}

export interface CommunitySkillDetail {
  id: string;
  name: string;
  description: string;
  installs: number;
  source: string;
  content: string | null;
  rawUrl: string | null;
  skillsShUrl: string | null;
  githubUrl: string | null;
}

export interface RegistryHealthProjection {
  available: boolean;
  reason?: string | null;
}

export async function getInstalledSkills(config: DaemonConfig): Promise<SkillListResponse> {
  return requestDaemonApi<SkillListResponse>(config, "getSkills");
}

export async function installSkillFromMarketplace(
  config: DaemonConfig,
  request: MarketplaceSkillInstallRequest,
): Promise<{ installed: boolean; skillDir: string; skill: SkillItem }> {
  return requestDaemonApi<
    { installed: boolean; skillDir: string; skill: SkillItem },
    MarketplaceSkillInstallRequest
  >(config, "postSkillsInstall", { body: request });
}

export async function updateMarketplaceSkill(
  config: DaemonConfig,
  slug: string,
  request: MarketplaceSkillUpdateRequest,
): Promise<SkillSaveResponse> {
  return requestDaemonApi<SkillSaveResponse, MarketplaceSkillUpdateRequest>(
    config,
    "putSkillsBySlug",
    { pathParams: { slug }, body: request },
  );
}

export async function removeMarketplaceSkill(config: DaemonConfig, slug: string): Promise<void> {
  await requestDaemonApi(config, "deleteSkillsBySlug", { pathParams: { slug } });
}

export function toMarketplaceSkillSlug(skillId: string): string | null {
  const base = skillId.trim().split("/").pop() ?? "";
  const slug = base
    .replace(/:/g, "-")
    .replace(/[^a-zA-Z0-9_-]/g, "")
    .toLowerCase();
  return /^[a-z0-9](?:[a-z0-9_-]{0,62})$/.test(slug) ? slug : null;
}
