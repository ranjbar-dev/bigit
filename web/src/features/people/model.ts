import type { Models } from "@/lib/api/client";

/** The pages of a user profile below `/users/<username>/` (GitLab's URLs). */
export const TABS = [
  { key: "activity", label: "Activity" },
  { key: "groups", label: "Groups" },
  { key: "contributed", label: "Contributed projects" },
  { key: "projects", label: "Personal projects" },
  { key: "snippets", label: "Snippets" },
] as const;
export type Tab = (typeof TABS)[number]["key"];

export function profileTab(value: string | undefined): Tab | undefined {
  return TABS.find((tab) => tab.key === value)?.key;
}

/** `/<username>`, or one of the profile's pages. */
export function profileHref(username: string, tab?: Tab) {
  const name = username.toLowerCase();
  return tab ? "/users/" + name + "/" + tab : "/" + name;
}

/** The username of a profile page's address: `/users/<name>/…` or `/<name>`. */
export function profileUsername(pathname: string) {
  const parts = pathname.split("/").filter(Boolean);
  const name =
    parts.at(0) === "users"
      ? parts.at(1)
      : parts.length === 1
        ? parts.at(0)
        : undefined;
  return name && /^[a-z0-9][a-z0-9_-]{0,62}$/.test(name) ? name : undefined;
}

export const peopleKeys = {
  profile: (username: string) => ["people", username] as const,
  calendar: (username: string) => ["people", username, "calendar"] as const,
  events: (username: string, count: number) =>
    ["people", username, "events", count] as const,
  list: (username: string, tab: Tab) => ["people", username, tab] as const,
};

/** Shades of a day by its number of contributions, as in GitLab. */
export const LEVELS = [0, 1, 10, 20, 30] as const;
export function level(count: number) {
  return LEVELS.findLastIndex((from) => count >= from);
}

export type Day = { date: string; count: number };
export type Week = { month?: string; days: (Day | undefined)[] };

const DAY = 86_400_000;
const iso = (time: number) => new Date(time).toISOString().slice(0, 10);

/**
 * The days `from`–`to` (inclusive, `YYYY-MM-DD`) as weeks that start on Sunday.
 * A week that holds the first of a month carries that day as `month`; the first
 * week does unless the next label would touch it.
 */
export function weeks(calendar: Models["ContributionCalendar"]): Week[] {
  const counts = new Map(calendar.days.map((day) => [day.date, day.count]));
  const first = Date.parse(calendar.from);
  const last = Date.parse(calendar.to);
  const result: Week[] = [];
  const start = first - new Date(first).getUTCDay() * DAY;
  for (let sunday = start; sunday <= last; sunday += 7 * DAY) {
    const days = Array.from({ length: 7 }, (_, index) => {
      const time = sunday + index * DAY;
      if (time < first || time > last) return undefined;
      const date = iso(time);
      return { date, count: counts.get(date) ?? 0 };
    });
    result.push({
      month: days.find((day) => day?.date.endsWith("-01"))?.date,
      days,
    });
  }
  if (result.length && !result.slice(0, 3).some((week) => week.month))
    result[0].month = calendar.from;
  return result;
}
