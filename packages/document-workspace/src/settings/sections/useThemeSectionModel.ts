import { resolveAccentColors, resolveTheme, useSettings } from "@rightkit/document-core/settings/settings";
import { accentPresets, defaultThemeId } from "@rightkit/document-core/settings/appearance";
import { themeById, type AccentPreset } from "@rightkit/document-core/settings/themes";

export function useThemeSectionModel() {
  const { settings, update, reset } = useSettings();
  const theme = resolveTheme(settings);
  const lightId = defaultThemeId("light");
  const darkId = defaultThemeId("dark");
  const lightPreset = themeById(lightId);
  const darkPreset = themeById(darkId);
  const accents = resolveAccentColors(settings);
  const primaryId = activeAccentId(settings.primaryAccentId, accents.primary, theme.mode);
  const secondaryId = activeAccentId(settings.secondaryAccentId, accents.secondary, theme.mode);

  /** The theme "follow the system" currently resolves to; null when a theme is picked outright. */
  const resolvedId = settings.themeId === "auto" ? theme.id : null;
  // Picking a preset accent drops the custom color of that slot.
  const selectPrimary = (primaryAccentId: string) =>
    update({ primaryAccentId, customPrimary: null });
  const selectSecondary = (secondaryAccentId: string) =>
    update({ secondaryAccentId, customSecondary: null });

  return {
    settings,
    update,
    reset,
    theme,
    lightId,
    darkId,
    lightPreset,
    darkPreset,
    primaryId,
    secondaryId,
    resolvedId,
    selectPrimary,
    selectSecondary,
  };
}

function activeAccentId(
  selectedId: string | null,
  color: string,
  mode: "dark" | "light",
): string | null {
  if (selectedId) return selectedId;
  return accentPresets().find((accent: AccentPreset) => accent[mode] === color)?.id ?? null;
}
