"use client";
import { useMemo, useState } from "react";
import type { Models } from "@/lib/api/client";
import { useFormat } from "@/features/shared/format";
import { cn } from "@/lib/utils";
import { level, LEVELS, weeks, type Day } from "./model";

/** One hue, light to dark on light and dark to light on dark surfaces. */
const SHADES = [
  "bg-zinc-200/70 dark:bg-zinc-800",
  "bg-indigo-200 dark:bg-indigo-900",
  "bg-indigo-400 dark:bg-indigo-600",
  "bg-indigo-600 dark:bg-indigo-400",
  "bg-indigo-900 dark:bg-indigo-200",
];
const WEEKDAYS = ["", "M", "", "W", "", "F", ""];

function contributions(count: number, number: (value: number) => string) {
  if (!count) return "No contributions";
  return number(count) + (count === 1 ? " contribution" : " contributions");
}

/** GitLab's contribution calendar: one cell per day of the last twelve months. */
export function ContributionCalendar({
  calendar,
}: {
  calendar: Models["ContributionCalendar"];
}) {
  const format = useFormat();
  const grid = useMemo(() => weeks(calendar), [calendar]);
  const [day, setDay] = useState<Day>();
  const months = useMemo(() => {
    const totals = new Map<string, number>();
    for (const { date, count } of calendar.days)
      totals.set(date.slice(0, 7), (totals.get(date.slice(0, 7)) ?? 0) + count);
    return [...totals];
  }, [calendar]);
  const month = (date: string, style: "short" | "long") =>
    new Intl.DateTimeFormat(format.locale, {
      month: style,
      year: style === "long" ? "numeric" : undefined,
      timeZone: "UTC",
    }).format(Date.parse(date));
  return (
    <div className="grid min-w-0 gap-3">
      <div className="overflow-x-auto pb-1" dir="ltr">
        <div
          aria-hidden
          className="grid w-max grid-flow-col grid-rows-[1rem_repeat(7,0.8125rem)] gap-[3px] text-[11px] leading-4 text-muted"
          onPointerLeave={() => {
            setDay(undefined);
          }}
        >
          <span />
          {WEEKDAYS.map((name, index) => (
            <span key={index} className="w-4 leading-[0.8125rem]">
              {name}
            </span>
          ))}
          {grid.map((week, column) => (
            <div key={column} className="contents">
              <span className="w-[0.8125rem] overflow-visible whitespace-nowrap">
                {week.month && month(week.month, "short")}
              </span>
              {week.days.map((cell, row) =>
                cell ? (
                  <span
                    key={cell.date}
                    data-date={cell.date}
                    data-level={level(cell.count)}
                    title={
                      contributions(cell.count, format.number) +
                      " · " +
                      format.date(cell.date)
                    }
                    className={cn(
                      "size-[0.8125rem] rounded-[3px] hover:outline-2 hover:outline-offset-1 hover:outline-accent",
                      SHADES[level(cell.count)],
                    )}
                    onPointerEnter={() => {
                      setDay(cell);
                    }}
                  />
                ) : (
                  <span key={row} />
                ),
              )}
            </div>
          ))}
        </div>
      </div>
      <div className="flex flex-wrap items-center justify-between gap-x-4 gap-y-1 text-xs text-muted">
        <span aria-hidden className="flex items-center gap-1">
          Less
          {LEVELS.map((from, index) => (
            <span
              key={from}
              title={
                from === 0 ? "No contributions" : String(from) + " or more"
              }
              className={cn("size-[0.8125rem] rounded-[3px]", SHADES[index])}
            />
          ))}
          More
        </span>
        <span aria-hidden>
          {day
            ? contributions(day.count, format.number) +
              " · " +
              format.date(day.date)
            : "Issues, merge requests, pushes and comments."}
        </span>
      </div>
      <table className="sr-only">
        <caption>Contributions by month</caption>
        <tbody>
          {months.map(([key, count]) => (
            <tr key={key}>
              <th scope="row">{month(key + "-01", "long")}</th>
              <td>{format.number(count)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
