import { useState } from "react";

export type SkillsView = "installed" | "proposals" | "training";

/** The open view and the reload that belongs to it. */
export function useSkillsView(refreshers: Record<SkillsView, () => void>) {
  const [view, setView] = useState<SkillsView>("installed");
  return { view, setView, refresh: refreshers[view] };
}
