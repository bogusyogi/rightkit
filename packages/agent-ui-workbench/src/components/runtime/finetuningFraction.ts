export function finetuningFraction(row: { qualifyingRecords: number; threshold: number }): number {
  return row.threshold > 0 ? row.qualifyingRecords / row.threshold : 0;
}
