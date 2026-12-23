import { useEffect, useState } from "react";
import { toMarketplaceSkillSlug, type CommunitySkillDetail, type CommunitySkillResult } from "@rightkit/agent-ui-core/lib/daemon/marketplaces";
import { type SkillMarketplaceScope, hasInstalledSkill } from "./skillInstall.js";

export interface UseSkillMarketplaceSearchOptions {
  projectCwd: string;
  results: CommunitySkillResult[];
  popularResults: CommunitySkillResult[];
  selectedSkill: CommunitySkillDetail | null;
  installedSlugs: string[] | Set<string>;
  onSearch: (query: string) => void;
  onInstall: (skill: CommunitySkillResult, scope: SkillMarketplaceScope, projectCwd?: string) => void;
  onScopeChange?: (scope: SkillMarketplaceScope) => void;
}

export function useSkillMarketplaceSearch({
  projectCwd,
  results,
  popularResults,
  selectedSkill,
  installedSlugs,
  onSearch,
  onInstall,
  onScopeChange,
}: UseSkillMarketplaceSearchOptions) {
  const [query, setQuery] = useState("");
  const [scope, setScope] = useState<SkillMarketplaceScope>("user");
  const searchActive = query.trim().length >= 2;
  const displayResults = searchActive ? results : popularResults;
  const selectedResult = selectedSkill
    ? displayResults.find((skill) => skill.id === selectedSkill.id) ?? results.find((skill) => skill.id === selectedSkill.id)
    : null;
  const selectedIsInstalled = selectedResult ? hasInstalledSkill(installedSlugs, selectedResult.skillId) : false;

  useEffect(() => {
    const normalized = query.trim();
    const timer = window.setTimeout(() => onSearch(normalized.length >= 2 ? normalized : ""), normalized.length >= 2 ? 300 : 0);
    return () => window.clearTimeout(timer);
  }, [onSearch, query]);

  function changeScope(next: SkillMarketplaceScope) {
    setScope(next);
    onScopeChange?.(next);
  }

  function install(skill: CommunitySkillResult) {
    if (toMarketplaceSkillSlug(skill.skillId)) onInstall(skill, scope, projectCwd || undefined);
  }

  return { query, setQuery, scope, changeScope, searchActive, displayResults, selectedResult, selectedIsInstalled, install };
}
