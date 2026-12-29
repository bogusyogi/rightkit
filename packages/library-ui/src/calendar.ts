/** Local midnight of the calendar day containing `ms`, shifted by `deltaDays` local calendar days. */
export function startOfLocalDay(ms: number, deltaDays = 0): number {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + deltaDays, 0, 0, 0, 0).getTime();
}
