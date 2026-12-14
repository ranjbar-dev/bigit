/**
 * Five-field cron (minute hour day-of-month month day-of-week), as the
 * server's schedules accept it, with an English description for the
 * schedule form. The server validates again and computes the next run.
 */

const MONTHS = [
  "JAN",
  "FEB",
  "MAR",
  "APR",
  "MAY",
  "JUN",
  "JUL",
  "AUG",
  "SEP",
  "OCT",
  "NOV",
  "DEC",
];
const DAYS = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
const MONTH_NAMES = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];
const DAY_NAMES = [
  "Sunday",
  "Monday",
  "Tuesday",
  "Wednesday",
  "Thursday",
  "Friday",
  "Saturday",
];

type Field = { name: string; min: number; max: number; names?: string[] };
const FIELDS: Field[] = [
  { name: "minute", min: 0, max: 59 },
  { name: "hour", min: 0, max: 23 },
  { name: "day of month", min: 1, max: 31 },
  { name: "month", min: 1, max: 12, names: MONTHS },
  { name: "day of week", min: 0, max: 7, names: DAYS },
];

type Item = { from: number; to: number; step: number; all: boolean };

function value(text: string, field: Field) {
  const upper = text.toUpperCase();
  const named = field.names?.indexOf(upper) ?? -1;
  if (named >= 0) return named + (field.names === MONTHS ? 1 : 0);
  if (!/^\d{1,2}$/.test(text)) return undefined;
  const n = Number(text);
  return n >= field.min && n <= field.max ? n : undefined;
}

function parseField(text: string, field: Field): Item[] | string {
  const items: Item[] = [];
  for (const part of text.split(",")) {
    const pieces = part.split("/");
    const range = pieces[0];
    const stepText = pieces.at(1);
    const extra = pieces.at(2);
    if (extra !== undefined || !range) return "Invalid " + field.name + ".";
    const step = stepText === undefined ? 1 : Number(stepText);
    if (
      !Number.isInteger(step) ||
      step < 1 ||
      (stepText !== undefined && !/^\d+$/.test(stepText))
    )
      return "Invalid step in " + field.name + ".";
    if (range === "*") {
      items.push({ from: field.min, to: field.max, step, all: true });
      continue;
    }
    const bounds = range.split("-");
    const a = bounds[0];
    const b = bounds.at(1);
    const more = bounds.at(2);
    if (more !== undefined) return "Invalid range in " + field.name + ".";
    const from = value(a, field);
    const to =
      b === undefined
        ? stepText === undefined
          ? from
          : field.max
        : value(b, field);
    if (from === undefined || to === undefined || to < from)
      return "Invalid " + field.name + ": " + part + ".";
    items.push({ from, to, step, all: false });
  }
  return items;
}

const two = (n: number) => String(n).padStart(2, "0");
const single = (items: Item[]) =>
  items.length === 1 && !items[0].all && items[0].from === items[0].to
    ? items[0].from
    : undefined;
const every = (items: Item[]) =>
  items.length === 1 && items[0].all && items[0].step === 1;

function list(items: Item[], name: (n: number) => string) {
  const parts = items.map((item) => {
    if (item.all)
      return "every " + (item.step > 1 ? String(item.step) + " " : "");
    if (item.from === item.to) return name(item.from);
    const range = name(item.from) + " through " + name(item.to);
    return item.step > 1 ? range + " (every " + String(item.step) + ")" : range;
  });
  return parts.length > 1
    ? parts.slice(0, -1).join(", ") + " and " + String(parts.at(-1))
    : parts[0];
}

export type CronDescription =
  { valid: true; text: string } | { valid: false; error: string };

export function describeCron(expression: string): CronDescription {
  const fields = expression.trim().split(/\s+/);
  if (fields.length !== 5 || !expression.trim())
    return {
      valid: false,
      error: "Use five fields: minute hour day-of-month month day-of-week.",
    };
  const parsed: Item[][] = [];
  for (let i = 0; i < 5; i++) {
    const result = parseField(fields[i], FIELDS[i]);
    if (typeof result === "string") return { valid: false, error: result };
    parsed.push(result);
  }
  const [minute, hour, dom, month, dow] = parsed;
  const m = single(minute);
  const h = single(hour);
  let time: string;
  if (m !== undefined && h !== undefined) time = "At " + two(h) + ":" + two(m);
  else if (every(minute) && every(hour)) time = "Every minute";
  else if (minute.length === 1 && minute[0].all && every(hour))
    time = "Every " + String(minute[0].step) + " minutes";
  else if (m !== undefined && every(hour))
    time = "At minute " + String(m) + " of every hour";
  else if (m !== undefined && hour.length === 1 && hour[0].all)
    time =
      "At minute " + String(m) + " of every " + String(hour[0].step) + " hours";
  else
    time =
      "At " +
      (every(minute) ? "every minute" : "minute " + list(minute, String)) +
      " past " +
      (every(hour) ? "every hour" : "hour " + list(hour, String));
  const days: string[] = [];
  if (!every(dom)) days.push("on day " + list(dom, String) + " of the month");
  if (!every(dow)) {
    const day = (n: number) => DAY_NAMES[n % 7];
    days.push((days.length ? "or " : "") + "on " + list(dow, day));
  }
  if (!every(month)) days.push("in " + list(month, (n) => MONTH_NAMES[n - 1]));
  if (!days.length)
    days.push(time.startsWith("At ") && h !== undefined ? "every day" : "");
  return {
    valid: true,
    text:
      [time, ...days]
        .filter(Boolean)
        .join(", ")
        .replace(/\bevery\s+$/, "") + ".",
  };
}

/** GitLab's interval presets for new schedules. */
export const CRON_PRESETS = [
  { label: "Every day (at 4:00)", value: "0 4 * * *" },
  { label: "Every week (Sunday at 4:00)", value: "0 4 * * 0" },
  { label: "Every month (day 1 at 4:00)", value: "0 4 1 * *" },
] as const;
