/**
 * GitLab's snooze choices for a to-do. Times are computed in the browser's
 * time zone and sent to the server as RFC 3339 UTC.
 */
export type SnoozePreset = "hour" | "tomorrow" | "week";

export const SNOOZE_LABELS: Record<SnoozePreset, string> = {
  hour: "For one hour",
  tomorrow: "Until tomorrow",
  week: "Until next week",
};

/** When a preset ends: in an hour, tomorrow at 8:00, or next Monday at 8:00. */
export function snoozeUntil(preset: SnoozePreset, now = new Date()): string {
  const at = new Date(now);
  if (preset === "hour") {
    at.setTime(now.getTime() + 60 * 60 * 1000);
    return at.toISOString();
  }
  // Monday of next week, or tomorrow.
  const days = preset === "tomorrow" ? 1 : (8 - now.getDay()) % 7 || 7;
  at.setDate(now.getDate() + days);
  at.setHours(8, 0, 0, 0);
  return at.toISOString();
}

/** A date picked in the dialog (`YYYY-MM-DD`) as 8:00 local time that day. */
export function snoozeUntilDate(date: string): string | undefined {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(date);
  if (!match) return undefined;
  const at = new Date(
    Number(match[1]),
    Number(match[2]) - 1,
    Number(match[3]),
    8,
  );
  return Number.isNaN(at.getTime()) ? undefined : at.toISOString();
}
