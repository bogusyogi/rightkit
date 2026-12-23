export function calendarDayOffset(at: Date, now: Date = new Date()): number {
  const startOf = (date: Date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  return Math.round((startOf(now) - startOf(at)) / 86_400_000);
}
