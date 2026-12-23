import type { SkillItem } from "@rightkit/agent-ui-core/lib/types";
import { hostAppSlug } from "../appSlug.js";

export interface HostSkillMetadata {
  requiresToolsets?: string[];
  benchmarkIds?: string[];
}

/** The host's own block of a skill's front matter: `metadata.<host name as an identifier>`. */
export function hostSkillMetadata(skill: SkillItem): HostSkillMetadata | undefined {
  const byHost: Readonly<Record<string, HostSkillMetadata | undefined>> = skill.metadata ?? {};
  return byHost[hostAppSlug()];
}
