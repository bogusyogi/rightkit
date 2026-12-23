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
  };
}

export function canScheduleRecipe(
  recipe: InstalledRecipe | null,
  draft: RecipeScheduleDraft,
  pending: boolean,
): boolean {
  return !pending && Boolean(recipe) && draft.cronExpr.trim().length > 0;
}
