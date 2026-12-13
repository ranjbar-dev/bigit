import { skipToken, useQuery } from "@tanstack/react-query";
import type { Models } from "@/lib/api/client";

/** Formatting preferences offered on the Preferences page (BCP 47 tags). */
export const LOCALES = [
  { tag: "en", label: "English" },
  { tag: "en-US", label: "English (United States)" },
  { tag: "en-GB", label: "English (United Kingdom)" },
  { tag: "de-DE", label: "Deutsch (Deutschland)" },
  { tag: "es-ES", label: "Español (España)" },
  { tag: "fr-FR", label: "Français (France)" },
  { tag: "it-IT", label: "Italiano (Italia)" },
  { tag: "nl-NL", label: "Nederlands (Nederland)" },
  { tag: "pl-PL", label: "Polski (Polska)" },
  { tag: "pt-BR", label: "Português (Brasil)" },
  { tag: "sv-SE", label: "Svenska (Sverige)" },
  { tag: "tr-TR", label: "Türkçe (Türkiye)" },
  { tag: "uk-UA", label: "Українська (Україна)" },
  { tag: "ru-RU", label: "Русский (Россия)" },
  { tag: "fa-IR", label: "فارسی (ایران)" },
  { tag: "ar-SA", label: "العربية (السعودية)" },
  { tag: "he-IL", label: "עברית (ישראל)" },
  { tag: "hi-IN", label: "हिन्दी (भारत)" },
  { tag: "ja-JP", label: "日本語 (日本)" },
  { tag: "ko-KR", label: "한국어 (대한민국)" },
  { tag: "zh-CN", label: "中文 (中国)" },
  { tag: "zh-TW", label: "中文 (台灣)" },
] as const;

/** Returns a canonical BCP 47 tag, or undefined for the browser default. */
export function safeLocale(locale: string | null | undefined) {
  if (!locale) return undefined;
  try {
    return Intl.getCanonicalLocales(locale)[0];
  } catch {
    return undefined;
  }
}

export function formatDateTime(
  value: string | number | Date,
  locale?: string | null,
) {
  const date = value instanceof Date ? value : new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  return new Intl.DateTimeFormat(safeLocale(locale), {
    dateStyle: "medium",
    timeStyle: "short",
  }).format(date);
}

const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ["year", 31536000],
  ["month", 2592000],
  ["week", 604800],
  ["day", 86400],
  ["hour", 3600],
  ["minute", 60],
];
/** "3 days ago", "in 2 hours", or "just now", GitLab style. */
export function formatRelative(
  value: string | number | Date,
  locale?: string | null,
  now = Date.now(),
) {
  const date = value instanceof Date ? value : new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  const seconds = Math.round((date.getTime() - now) / 1000);
  const format = new Intl.RelativeTimeFormat(safeLocale(locale), {
    numeric: "auto",
  });
  for (const [unit, size] of UNITS)
    if (Math.abs(seconds) >= size)
      return format.format(Math.trunc(seconds / size), unit);
  return format.format(0, "second") === "now"
    ? "just now"
    : format.format(0, "second");
}

/** A calendar date (`YYYY-MM-DD`) without shifting it across time zones. */
export function formatDate(value: string, locale?: string | null) {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(value);
  if (!match) return value;
  return new Intl.DateTimeFormat(safeLocale(locale), {
    dateStyle: "medium",
    timeZone: "UTC",
  }).format(Date.UTC(+match[1], +match[2] - 1, +match[3]));
}

export function formatNumber(value: number, locale?: string | null) {
  return new Intl.NumberFormat(safeLocale(locale)).format(value);
}

/**
 * Formatters bound to the signed-in user's locale preference. Reads the
 * cached account (loaded by the app shell) without issuing its own request.
 */
export function useFormat() {
  const locale = useQuery<Models["User"]>({
    queryKey: ["user"],
    queryFn: skipToken,
  }).data?.locale;
  return {
    locale: safeLocale(locale),
    dateTime: (value: string | number | Date) => formatDateTime(value, locale),
    number: (value: number) => formatNumber(value, locale),
    relative: (value: string | number | Date) => formatRelative(value, locale),
    date: (value: string) => formatDate(value, locale),
  };
}
