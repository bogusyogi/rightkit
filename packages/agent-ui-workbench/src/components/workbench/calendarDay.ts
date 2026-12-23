export function calendarDayOffset(at: Date, now: Date = new Date()): number {
  const startOf = (date: Date) => new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
  return Math.round((startOf(now) - startOf(at)) / 86_400_000);
}

export function calendarDayLabel(
  iso: string,
  wording: { today: string; yesterday: string },
  now: Date = new Date(),
): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "";
  const time = at.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  const days = calendarDayOffset(at, now);
  if (days === 0) return `${wording.today}, ${time}`;
  if (days === 1) return `${wording.yesterday}, ${time}`;
  const day = at.toLocaleDateString(undefined, {
    weekday: "short",
    month: "short",
    day: "numeric",
    ...(at.getFullYear() === now.getFullYear() ? {} : { year: "numeric" }),
  });
  return `${day}, ${time}`;
}
