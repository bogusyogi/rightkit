export type Level = "ok" | "warn" | "bad";

const RANK: Record<Level, number> = { ok: 0, warn: 1, bad: 2 };

export const levelRank = (level: Level): number => RANK[level];

export const maxLevel = (a: Level, b: Level): Level => (RANK[b] > RANK[a] ? b : a);

export function levelFor(fraction: number, warn = 0.7, bad = 0.9): Level {
  if (fraction >= bad) return "bad";
  if (fraction >= warn) return "warn";
  return "ok";
}

export function pressureLevel(pressure: string): Level {
  const s = pressure.toLowerCase();
  if (/critical|urgent/.test(s)) return "bad";
  if (/warn|elevated/.test(s)) return "warn";
  return "ok";
}

/** A fraction held between 0 and 1. */
export const clampFraction = (fraction: number): number => Math.min(Math.max(fraction, 0), 1);

/** A fraction as a whole percentage between 0 and 100. */
export const wholePercent = (fraction: number): number => Math.round(clampFraction(fraction) * 100);
