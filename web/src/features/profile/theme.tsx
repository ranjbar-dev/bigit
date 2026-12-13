"use client";
import { useEffect, useRef } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTheme } from "next-themes";
import { api, read, type Models } from "@/lib/api/client";

export const THEMES = ["system", "light", "dark"] as const;
export type Theme = (typeof THEMES)[number];
export function isTheme(value: unknown): value is Theme {
  return THEMES.some((theme) => theme === value);
}

/**
 * Applies the theme stored on the user record once it is known, so the
 * preference follows the user across devices. Only reacts when the stored
 * value changes, so local switches made before it loads are not undone twice.
 */
export function ThemeSync({ user }: { user?: Models["User"] }) {
  const { theme, setTheme } = useTheme();
  const applied = useRef<string | null>(null);
  const stored = user?.theme;
  useEffect(() => {
    if (!isTheme(stored) || applied.current === stored) return;
    applied.current = stored;
    if (theme !== stored) setTheme(stored);
  }, [stored, theme, setTheme]);
  return null;
}

/** Saves a theme to the profile and applies it on this device. */
export function usePersistTheme() {
  const client = useQueryClient();
  const { setTheme } = useTheme();
  return async (theme: Theme) => {
    setTheme(theme);
    const user = client.getQueryData<Models["User"]>(["user"]);
    // A read-only impersonation session cannot change the profile.
    if (!user || user.impersonator_id != null || user.theme === theme) return;
    client.setQueryData(
      ["user"],
      await read(api.PATCH("/api/v1/user", { body: { theme } })),
    );
  };
}
