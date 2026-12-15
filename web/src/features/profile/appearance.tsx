"use client";
import { useState } from "react";
import { z } from "zod";
import { toast } from "sonner";
import { Monitor, Moon, Sun } from "lucide-react";
import { useTheme } from "next-themes";
import { useQueryClient } from "@tanstack/react-query";
import { Select } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import { Field, Form, Panel, Section } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import {
  LOCALES,
  formatDateTime,
  formatNumber,
  safeLocale,
} from "@/features/shared/format";
import { api, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { THEMES } from "./theme";

const themeOptions = {
  light: { label: "Light", icon: Sun },
  dark: { label: "Dark", icon: Moon },
  system: { label: "Match system", icon: Monitor },
} as const;

export const preferencesSchema = z.object({
  theme: z.enum(THEMES, "Choose a theme."),
  locale: z
    .string()
    .refine((tag) => safeLocale(tag) !== undefined, "Choose a locale."),
});

// Fixed sample values so the preview does not change between renders.
const SAMPLE_DATE = Date.UTC(2026, 2, 14, 15, 30);
const SAMPLE_NUMBER = 1234567.89;

export function Appearance() {
  const user = useAccount().data;
  if (!user) return <Loading variant="page" />;
  return (
    <Section
      title="Preferences"
      description="Choose how BiGit looks and how dates and numbers are shown. Preferences are saved to your account and follow you on every device."
    >
      <PreferencesForm user={user} />
    </Section>
  );
}

function PreferencesForm({ user }: { user: Models["User"] }) {
  const client = useQueryClient();
  const { setTheme } = useTheme();
  const stored = THEMES.find((theme) => theme === user.theme) ?? "system";
  const [theme, chooseTheme] = useState<string>(stored);
  const [locale, chooseLocale] = useState(safeLocale(user.locale) ?? "en");
  const known = LOCALES.some((entry) => entry.tag === locale);
  return (
    <Form
      submit="Save changes"
      className="justify-items-start [&>*]:w-full [&>button]:w-auto"
      onSave={async (fields) => {
        const body = preferencesSchema.parse(fields);
        const updated = await read(api.PATCH("/api/v1/user", { body }));
        client.setQueryData(["user"], updated);
        setTheme(body.theme);
        toast.success("Preferences saved");
      }}
    >
      <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <div className="grid content-start gap-1.5">
          <h2 className="text-base font-semibold">Appearance</h2>
          <p className="text-muted">
            Use a light or dark interface, or follow your operating system.
          </p>
        </div>
        <fieldset className="grid min-w-0 gap-3 sm:grid-cols-3">
          <legend className="sr-only">Theme</legend>
          {THEMES.map((value) => {
            const { label, icon: Icon } = themeOptions[value];
            return (
              <label
                key={value}
                className={cn(
                  "flex min-h-24 cursor-pointer flex-col items-start justify-between gap-3 rounded-lg border p-4 has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-3 has-[:focus-visible]:outline-accent",
                  theme === value
                    ? "border-indigo-600 bg-indigo-50 dark:border-indigo-400 dark:bg-indigo-400/10"
                    : "border-line hover:bg-zinc-50 dark:hover:bg-zinc-800/50",
                )}
              >
                <Icon aria-hidden="true" className="size-5 text-muted" />
                <span className="flex items-center gap-2 font-medium">
                  <input
                    type="radio"
                    name="theme"
                    value={value}
                    checked={theme === value}
                    onChange={() => {
                      chooseTheme(value);
                    }}
                    className="size-4 accent-indigo-600 focus-visible:outline-none"
                  />
                  {label}
                </span>
              </label>
            );
          })}
        </fieldset>
      </Panel>
      <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <div className="grid content-start gap-1.5">
          <h2 className="text-base font-semibold">Localization</h2>
          <p className="text-muted">
            The interface stays in English. This setting controls date, time and
            number formats.
          </p>
        </div>
        <div className="grid max-w-md min-w-0 gap-4">
          <Field label="Date and number format">
            <Select
              name="locale"
              value={locale}
              onChange={(e) => {
                chooseLocale(e.currentTarget.value);
              }}
            >
              {!known && <option value={locale}>{locale}</option>}
              {LOCALES.map(({ tag, label }) => (
                <option key={tag} value={tag} lang={tag}>
                  {label} · {tag}
                </option>
              ))}
            </Select>
          </Field>
          <dl
            aria-label="Format preview"
            className="grid gap-1 rounded-lg border border-line bg-zinc-50 p-3 text-xs dark:bg-zinc-900"
          >
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-muted">Date</dt>
              <dd>{formatDateTime(SAMPLE_DATE, locale)}</dd>
            </div>
            <div className="flex flex-wrap gap-x-2">
              <dt className="text-muted">Number</dt>
              <dd>{formatNumber(SAMPLE_NUMBER, locale)}</dd>
            </div>
          </dl>
        </div>
      </Panel>
    </Form>
  );
}
