import { headers } from "next/headers";
import type { Models } from "./client";

const THEMES = new Set(["system", "light", "dark"]);

/**
 * Reads the signed-in user's stored theme on the server so the first paint
 * already uses it on a device that has no local theme yet. Any failure falls
 * back to the system theme; the client re-applies the stored value later.
 */
export async function serverTheme(): Promise<string> {
  const base = process.env.INTERNAL_API_URL;
  const cookie = (await headers()).get("cookie");
  if (!base || !cookie?.includes("__Host-bigit_session=")) return "system";
  try {
    const response = await fetch(base.replace(/\/+$/, "") + "/user", {
      headers: { cookie, accept: "application/json" },
      cache: "no-store",
      redirect: "error",
      signal: AbortSignal.timeout(1500),
    });
    if (!response.ok) return "system";
    const user = (await response.json()) as Partial<Models["User"]>;
    return typeof user.theme === "string" && THEMES.has(user.theme)
      ? user.theme
      : "system";
  } catch {
    return "system";
  }
}
