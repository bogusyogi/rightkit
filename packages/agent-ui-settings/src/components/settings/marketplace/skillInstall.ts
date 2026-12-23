import { toMarketplaceSkillSlug } from "@rightkit/agent-ui-core/lib/daemon/marketplaces";

export type SkillMarketplaceScope = "user" | "project";

export function installCount(value: number): string {
  if (value < 1_000) return String(value);
  if (value < 1_000_000) return `${(value / 1_000).toFixed(value >= 10_000 ? 0 : 1)}k`;
  return `${(value / 1_000_000).toFixed(value >= 10_000_000 ? 0 : 1)}m`;
}

export function hasInstalledSkill(installedSlugs: string[] | Set<string>, skillId: string): boolean {
  const slug = toMarketplaceSkillSlug(skillId);
  if (!slug) return false;
  return installedSlugs instanceof Set ? installedSlugs.has(slug) : installedSlugs.includes(slug);
}
