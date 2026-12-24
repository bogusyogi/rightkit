import type { InstalledRecipe, RecipeScheduleDraft } from "@rightkit/agent-ui-core/lib/types";

export function recipeToolset(recipe: InstalledRecipe, fallback: string): string {
  return recipe.recipe.settings.toolset || recipe.recipe.requiredToolsets[0] || fallback;
}

export function recipeActionState(pendingId: string | null) {
  return {
    busy: pendingId !== null,
    rendering: pendingId?.startsWith("render:") ?? false,
    running: pendingId?.startsWith("run:") ?? false,
    scheduling: pendingId?.startsWith("schedule:") ?? false,
    loadingFile: pendingId === "install-file",
    validating: pendingId === "validate",
    installing: pendingId === "install",
    installingUrl: pendingId === "install-url",
  };
}

export function canScheduleRecipe(
  recipe: InstalledRecipe | null,
  draft: RecipeScheduleDraft,
  pending: boolean,
): boolean {
  return !pending && Boolean(recipe) && draft.cronExpr.trim().length > 0;
}

export function canInstallRecipeUrl(url: string, pendingId: string | null): boolean {
  return pendingId === null && Boolean(url.trim());
}

/** Render, run and schedule need a selected recipe and nothing else in flight. */
export function canActOnRecipe(selectedRecipeId: string | null, pendingId: string | null): boolean {
  return Boolean(selectedRecipeId) && pendingId === null;
}

/** A recipe never validated is coloured as a warning. */
export function recipeListVerdict<Verdict>(recipe: { latestValidation?: { verdict: Verdict } | null }): Verdict | "warn" {
  return recipe.latestValidation?.verdict ?? "warn";
}

export function recipeHashPreview(hash: string): string {
  return hash.slice(0, 18);
}

/** A run's artifact can be opened only when the run produced one. */
export function canOpenRunArtifact(run: { resultArtifactId?: string | null }): boolean {
  return Boolean(run.resultArtifactId);
}
