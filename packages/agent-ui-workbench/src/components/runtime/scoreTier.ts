export type ScoreTier = "high" | "medium" | "low";

/** Grades an evaluation score or success rate between 0 and 1. */
export function scoreTier(score: number): ScoreTier {
  if (score >= 0.85) return "high";
  if (score >= 0.6) return "medium";
  return "low";
}

export function mopRateTier(rate: number): "good" | "danger" {
  return rate > 0.1 ? "danger" : "good";
}
