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
