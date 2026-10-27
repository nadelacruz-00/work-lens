// Times and durations as the user sees them (local 24-hour, `2h 34m`).

const HH_MM = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", hourCycle: "h23" });

const DAY_MONTH = new Intl.DateTimeFormat("en-GB", { day: "2-digit", month: "short" });

/** `ms` as local `24 Oct`. */
export function dayMonth(ms: number): string {
  return DAY_MONTH.format(ms);
}

/** `ms` as local `24 Oct 10:42`. */
export function dayMonthTime(ms: number): string {
  return `${DAY_MONTH.format(ms)} ${hhmm(ms)}`;
}

/** `ms` as local `HH:MM`. */
export function hhmm(ms: number): string {
  return HH_MM.format(ms);
}

/**
 * `30s`, `5m`, `1h` or `2h 34m` (core `format::format`): negative values clamp to
 * `0s`; fractions of a second, minute or hour truncate.
 */
export function formatDuration(ms: number): string {
  const totalSecs = Math.floor(Math.max(0, ms) / 1000);
  const hours = Math.floor(totalSecs / 3600);
  const minutes = Math.floor(totalSecs / 60) % 60;
  if (hours === 0 && minutes === 0) return `${totalSecs}s`;
  if (hours === 0) return `${minutes}m`;
  if (minutes === 0) return `${hours}h`;
  return `${hours}h ${minutes}m`;
}

/** Fills `{name}` placeholders of a copy template. */
export const fill = (template: string, values: Record<string, string | number>): string =>
  template.replace(/\{(\w+)\}/g, (_, k: string) => String(values[k] ?? ""));

/** Hours with at most one decimal, no trailing `.0`: `41`, `32.5`. */
export function hoursLabel(minutes: number): string {
  const h = Math.round((Math.max(0, minutes) / 60) * 10) / 10;
  return String(h);
}

/** `YYYY-MM-DD` as a local date at noon (safe across DST edges). */
export function parseDay(day: string): Date {
  const [y = 1970, m = 1, d = 1] = day.split("-").map(Number);
  return new Date(y, m - 1, d, 12);
}

/** A local date as `YYYY-MM-DD`. */
export function dayString(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}
