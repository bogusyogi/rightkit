export type PorcelainMode = "light" | "dark";

export interface PorcelainTokens {
  bg: string;
  side: string;
  card: string;
  ink: string;
  ink2: string;
  ink3: string;
  hair: string;
  ok: string;
  warn: string;
  warnBg: string;
  liquid: readonly [string, string, string];
  amber: readonly [string, string, string];
}

/**
 * The page-body colour set. `bg` and `side` are the page plane and a sidebar-grade surface for body panels; they
 * are never applied to an app shell's chrome. Values match `porcelain.css`, `rightkit-theme`'s `porcelain` module
 * and `RightKitDesign`'s `PorcelainPalette`.
 */
export const PORCELAIN: Readonly<Record<PorcelainMode, PorcelainTokens>> = {
  light: {
    bg: "#F7F6F2",
    side: "#F2F0EA",
    card: "#FFFFFF",
    ink: "#181715",
    ink2: "#57534E",
    ink3: "#6F6962",
    hair: "rgba(24, 23, 21, 0.11)",
    ok: "#2F6B4F",
    warn: "#8A4B08",
    warnBg: "#FBF1DE",
    liquid: ["#FBFAF6", "#B9D6C8", "#D9C29B"],
    amber: ["#FFF6E2", "#E9B872", "#C2772B"],
  },
  dark: {
    bg: "#0F0F10",
    side: "#141415",
    card: "#1A1A1C",
    ink: "#F3F1EC",
    ink2: "#B5B0A8",
    ink3: "#948F87",
    hair: "rgba(255, 255, 255, 0.11)",
    ok: "#7FC4A2",
    warn: "#E9B872",
    warnBg: "#2B2217",
    liquid: ["#F3F1EC", "#6FA892", "#B4996A"],
    amber: ["#FFF6E2", "#E9B872", "#C2772B"],
  },
};

/** Type and shape values shared by every surface. */
export const PORCELAIN_SHAPE = {
  pageTitle: { size: 32, weight: 600, tracking: "-0.03em" },
  sectionTitle: { size: 15, weight: 600 },
  cardRadius: 16,
  buttonRadius: 10,
  buttonMinHeight: 44,
} as const;

export const LIQUID_STATES = ["resting", "working", "needs-you", "listening", "done"] as const;
export type LiquidState = (typeof LIQUID_STATES)[number];

/** The class list for a liquid form element in a state. The element sits inside `.rk-porcelain`. */
export function liquidClassName(state: LiquidState = "resting"): string {
  return state === "resting" ? "rk-liquid" : `rk-liquid rk-liquid--${state}`;
}

/**
 * Whether a state may rely on colour alone: never. `needs-you` must always be drawn with a count and a label;
 * the others carry a label when motion is reduced.
 */
export function liquidNeedsCount(state: LiquidState): boolean {
  return state === "needs-you";
}
