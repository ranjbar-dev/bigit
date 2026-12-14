"use client";
import { useEffect, useSyncExternalStore } from "react";
import { z } from "zod";
import { api, complete, read } from "@/lib/api/client";
import { Input } from "@/components/ui/input";
import { Field } from "@/features/shared/form";
import { useAccount } from "./account";

// Re-authentication (sudo mode) belongs to the session and lasts ten minutes on the
// server. The browser remembers only when it ends, so that forms ask for the password
// once per window. The server still decides: a request outside the window is refused.
const MARGIN = 15_000;
let until = 0;
const listeners = new Set<() => void>();

function notify() {
  for (const listener of listeners) listener();
}

function publish(expiresAt: string | null | undefined) {
  const next = expiresAt ? Date.parse(expiresAt) : 0;
  const value = Number.isFinite(next) ? next : 0;
  if (value === until) return;
  until = value;
  notify();
}

/** True while the session is re-authenticated (with a safety margin). */
export function elevated(now = Date.now()) {
  return until - MARGIN > now;
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Whether the session is in sudo mode right now; re-renders when that changes. */
export function useElevated() {
  // Reads the account the shell already loaded; this hook never starts a request itself.
  const { data } = useAccount(false);
  useEffect(() => {
    if (data) publish(data.sudo_expires_at);
  }, [data]);
  const active = useSyncExternalStore(
    subscribe,
    () => elevated(),
    () => false,
  );
  useEffect(() => {
    if (!active) return;
    const timer = setTimeout(
      notify,
      Math.max(until - MARGIN - Date.now(), 0) + 50,
    );
    return () => {
      clearTimeout(timer);
    };
  }, [active]);
  return active;
}

/** The password field of a sensitive form. Hidden while sudo mode is active. */
export function CurrentPassword() {
  const active = useElevated();
  if (active) return null;
  return (
    <Field
      label="Current password"
      hint="Confirm your password to authorize this change. You will not be asked again for 10 minutes."
    >
      <Input
        required
        type="password"
        name="password"
        maxLength={128}
        autoComplete="current-password"
      />
    </Field>
  );
}

/** Enter sudo mode with the form's password, unless the session is already in it. */
export async function sudo(input: unknown) {
  if ((input === undefined || input === null || input === "") && elevated())
    return;
  const password = z
    .string({ error: "Enter your current password." })
    .min(1, "Enter your current password.")
    .max(128)
    .parse(input);
  await complete(api.POST("/api/v1/auth/sudo", { body: { password } }));
  const account = await read(api.GET("/api/v1/user"));
  publish(account.sudo_expires_at);
}
