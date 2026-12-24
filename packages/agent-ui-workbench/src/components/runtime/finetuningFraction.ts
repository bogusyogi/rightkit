export function finetuningFraction(row: { qualifyingRecords: number; threshold: number }): number {
  return row.threshold > 0 ? row.qualifyingRecords / row.threshold : 0;
}

/** The fraction as a progress bar shows it, capped at full. */
export function finetuningProgress(row: Parameters<typeof finetuningFraction>[0]): number {
  return Math.min(1, finetuningFraction(row));
}
