/** Engine ids, shipped defaults and control ranges of a video edit. Every label is the host's. */
import type { BatchPreset, PackagePlatform } from "./media.js";

/** Cut styles `recipe.run` takes, gentlest first. */
export const CUT_STYLES = ["natural", "tight", "punchy"] as const;
/** Delivery formats a recipe may name (`rightkit_video_project::render::FORMATS`). */
export const OUTPUT_FORMATS = ["16:9", "9:16", "1:1"] as const;
/** Colour presets the engine ships (`rightkit-color`'s color-presets.json). */
export const COLOR_PRESET_IDS = ["neutral", "hdr-natural", "hdr-soft", "apple-log-natural", "talking-head-auto", "warm", "cool", "lift"] as const;
export type ColorPresetId = (typeof COLOR_PRESET_IDS)[number];
/** Audio presets built into `rightkit-audio`; an empty string means none. */
export const AUDIO_PRESET_IDS = ["talking-head", "podcast", "noisy-room"] as const;
export type AudioPresetId = (typeof AUDIO_PRESET_IDS)[number];
/** Render presets an export offers (TikTok shares the reels render). */
export const RENDER_PRESETS = ["youtube", "reels", "square"] as const;
/** Render presets a batch can deliver, in plan order. */
export const BATCH_PRESETS: readonly BatchPreset[] = ["youtube", "reels", "tiktok", "square"];
/** Platforms `package.build` packages for. */
export const PACKAGE_PLATFORMS: readonly PackagePlatform[] = ["youtube", "shorts", "reels", "tiktok"];

/** The music bed slider, dB under the mix. The engine accepts any level of 0 or less; this is the offered span inside it. */
export const MUSIC_LEVEL_DB = { min: -40, max: -6, step: 1 } as const;
/** LUT strength, percent. The engine accepts 0 to 100. */
export const LUT_INTENSITY_PCT = { min: 0, max: 100, step: 5 } as const;

/** What an unset setting means. */
export const FINISHING_DEFAULTS: {
  cutStyle: (typeof CUT_STYLES)[number]; color: string; audio: string; musicLevelDb: number;
  lutIntensity: number; matchShots: boolean; burnCaptions: boolean;
} = { cutStyle: "natural", color: "neutral", audio: "talking-head", musicLevelDb: -24, lutIntensity: 100, matchShots: true, burnCaptions: true };

const RECIPE_STAGES = ["transcribe", "analyse", "takes", "cut", "captions", "framing", "colour", "audio", "music"] as const;
export type RecipeStageId = (typeof RECIPE_STAGES)[number];
export type RecipeStageRow = { id: RecipeStageId; format?: undefined } | { id: `render:${string}`; format: string };

/** The rows of a recipe run: the fixed `recipe.stage` ids, then one render per chosen format. */
export function recipeStages(formats: readonly string[]): RecipeStageRow[] {
  return [
    ...RECIPE_STAGES.map((id) => ({ id })),
    ...formats.map((format) => ({ id: `render:${format}` as const, format })),
  ];
}

/** The value a recipe stores for a chosen music asset: its timeline source when it has one, else the library id. */
export const musicChoiceId = (asset: { assetId: string; sourceId?: string | null }): string => asset.sourceId ?? asset.assetId;
