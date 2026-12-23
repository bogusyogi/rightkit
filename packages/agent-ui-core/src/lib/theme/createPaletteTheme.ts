import { create } from "zustand";
import { applyStoredThemeSync, createThemeStore } from "@rightkit/react-shell";
import { applyTokens, presetTokens, type TokenPreset } from "@rightkit/theme";
import { writeStored } from "../failures.js";

export type Theme = "dark" | "light";

export interface SiblingPaletteData {
  label: string;
  dark: Record<string, string>;
  light: Record<string, string>;
}

export interface PaletteThemeOptions<Id extends string> {
  /** The palette the host's stylesheet already is; no preset is applied for it. */
  defaultPalette: { id: Id; label: string };
  /** Every other palette, keyed by id. A light preset layers its overrides over the dark tokens. */
  siblings: Record<string, SiblingPaletteData>;
  themeStorageKey: string;
  paletteStorageKey: string;
}

export interface PaletteThemeState<Id extends string> {
  palette: Id;
  setPalette: (palette: Id) => void;
}

/** The host's theme choice plus its palette choice, applied as RightKit token presets. */
export function createPaletteTheme<Id extends string>(options: PaletteThemeOptions<Id>) {
  const { defaultPalette, siblings, paletteStorageKey } = options;
  const palettes: { id: Id; label: string }[] = [
    defaultPalette,
    ...Object.keys(siblings).map((id) => ({ id: id as Id, label: siblings[id].label })),
  ];
  const presets: Record<string, Record<Theme, TokenPreset>> = Object.fromEntries(
    Object.keys(siblings).map((id) => [
      id,
      {
        dark: { id, mode: "dark", tokens: siblings[id].dark },
        light: { id, mode: "light", tokens: { ...siblings[id].dark, ...siblings[id].light } },
      },
    ]),
  ) as Record<string, Record<Theme, TokenPreset>>;

  const themeOptions = {
    storageKey: options.themeStorageKey,
    darkRemovesAttribute: true,
    defaultChoice: "dark" as const,
  };
  const shellThemeStore = createThemeStore(themeOptions);

  function readStoredPalette(): Id {
    try {
      const v = localStorage.getItem(paletteStorageKey);
      return palettes.some((p) => p.id === v) ? (v as Id) : defaultPalette.id;
    } catch {
      return defaultPalette.id;
    }
  }

  function toTheme(choice: "light" | "dark" | "system"): Theme {
    return shellThemeStore.resolved(choice);
  }

  let undoPalette: (() => void) | null = null;
  function applyPalette(palette: Id, theme: Theme) {
    if (typeof document === "undefined" || !document.documentElement) return;
    undoPalette?.();
    undoPalette = null;
    if (palette === defaultPalette.id) return;
    undoPalette = applyTokens(presetTokens(presets[palette][theme]));
  }

  applyStoredThemeSync(themeOptions);
  const initialPalette = readStoredPalette();
  applyPalette(initialPalette, toTheme(shellThemeStore.read()));
  let activePalette: Id = initialPalette;
  shellThemeStore.subscribe((choice) => applyPalette(activePalette, toTheme(choice)));

  const useThemeStore = create<PaletteThemeState<Id>>((set) => ({
    palette: initialPalette,
    setPalette(palette) {
      activePalette = palette;
      applyPalette(palette, toTheme(shellThemeStore.read()));
      writeStored(paletteStorageKey, palette);
      set({ palette });
    },
  }));

  return { palettes, shellThemeStore, useThemeStore };
}
