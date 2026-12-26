import {
  toMarketplaceSkillSlug,
  type CommunitySkillDetail,
  type CommunitySkillResult,
  type RegistryHealthProjection,
} from "@rightkit/agent-ui-core/lib/daemon/marketplaces";

export type SkillMarketplaceScope = "user" | "project";

export interface SkillMarketplaceProps {
  projectCwd?: string;
  results: CommunitySkillResult[];
  popularResults?: CommunitySkillResult[];
  selectedSkill?: CommunitySkillDetail | null;
  installedSlugs?: string[] | Set<string>;
  health?: RegistryHealthProjection | null;
  searching?: boolean;
  refreshing?: boolean;
  detailLoading?: boolean;
  detailError?: string | null;
  operationLoading?: string | null;
  onSearch: (query: string) => void;
  onRefresh?: () => void;
  onSelect: (skill: CommunitySkillResult) => void;
  onClearSelection?: () => void;
  onInstall: (skill: CommunitySkillResult, scope: SkillMarketplaceScope, cwd?: string) => void | Promise<void>;
  onScopeChange?: (scope: SkillMarketplaceScope) => void;
}

export function installCount(value: number): string {
  if (value < 1_000) return String(value);
  // Precision and unit follow the rounded figure, so 999_999 reads "1.0m" rather than "1000k".
  const thousands = value / 1_000;
  if (Math.round(thousands) < 1_000) return `${thousands.toFixed(thousands < 9.95 ? 1 : 0)}k`;
  const millions = value / 1_000_000;
  return `${millions.toFixed(millions < 9.95 ? 1 : 0)}m`;
}

export function hasInstalledSkill(installedSlugs: string[] | Set<string>, skillId: string): boolean {
  const slug = toMarketplaceSkillSlug(skillId);
  if (!slug) return false;
  return installedSlugs instanceof Set ? installedSlugs.has(slug) : installedSlugs.includes(slug);
}

export function skillRowState(
  skill: { id: string; skillId: string },
  installedSlugs: string[] | Set<string>,
  operationLoading: string | null,
) {
  const installed = hasInstalledSkill(installedSlugs, skill.skillId);
  const valid = toMarketplaceSkillSlug(skill.skillId) !== null;
  const pending = operationLoading === skill.id;
  return { installed, valid, pending, canInstall: !installed && valid && !pending };
}
