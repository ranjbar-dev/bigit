"use client";
import { useEffect, useSyncExternalStore } from "react";
import { z } from "zod";
import { api, complete, read } from "@/lib/api/client";
import { Input } from "@/components/ui/input";
import { Field, noteConfirmation, StepFailure } from "@/features/shared/form";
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

// A window end the server has since refused (403 `sudo_required`). A cached account
// can still report it; it is not trusted again.
let refused = 0;

function publish(expiresAt: string | null | undefined) {
  const next = expiresAt ? Date.parse(expiresAt) : 0;
  const value = Number.isFinite(next) ? next : 0;
  if (value === until || (value !== 0 && value === refused)) return;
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

/**
 * The signed-in person's password, as the form field `password`.
 *
 * A hidden, unnamed `autocomplete="username"` field with the signed-in username comes
 * first, so password managers fill this account's password even when the form has other
 * username-like fields (inviting a user, adding a member). It has no `name`, so it is
 * never submitted.
 */
export function PasswordField({ hint }: { hint: string }) {
  const { data } = useAccount(false);
  return (
    <>
      {data && (
        <input
          hidden
          readOnly
          tabIndex={-1}
          aria-hidden="true"
          type="text"
          autoComplete="username"
          value={data.username}
          data-testid="sudo-username"
        />
      )}
      <Field label="Current password" hint={hint}>
        <Input
          required
          type="password"
          name="password"
          maxLength={128}
          autoComplete="current-password"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
        />
      </Field>
    </>
  );
}

/** The password field of a sensitive form. Hidden while sudo mode is active. */
export function CurrentPassword() {
  if (useElevated()) return null;
  return (
    <PasswordField hint="Confirm your password to authorize this change. You will not be asked again for 10 minutes." />
  );
}

/** Validates a typed password like the server does, without changing it. */
export function typedPassword(input: unknown) {
  return z
    .string({ error: "Enter your current password." })
    .min(1, "Enter your current password.")
    .max(128, "Use at most 128 characters.")
    .parse(input);
}

const STEP = "Password confirmation failed";
let inflight: Promise<void> | undefined;

/**
 * Enter sudo mode with the form's password, unless the session is already in it. The
 * password is sent exactly as entered (no trimming or normalization, as at sign-in).
 * A failure is a {@link StepFailure}, so the form says that this step failed and why.
 */
export async function sudo(input: unknown) {
  // One confirmation at a time: it rotates the session, so a second one sent with the
  // old cookie would be refused.
  if (inflight) await inflight.catch(() => undefined);
  if (elevated()) return;
  const password = typedPassword(input);
  const run = confirm(password);
  inflight = run;
  try {
    await run;
  } finally {
    inflight = undefined;
  }
}

async function confirm(password: string) {
  try {
    await complete(api.POST("/api/v1/auth/sudo", { body: { password } }));
  } catch (failure) {
    throw new StepFailure(STEP, failure);
  }
  noteConfirmation();
  // The server's window end. Without it the field stays visible; the server decides.
  const account = await read(api.GET("/api/v1/user")).catch(() => undefined);
  if (account) publish(account.sudo_expires_at);
}

/**
 * When the server says sudo mode has ended (clock skew, a rotation elsewhere), show the
 * password field again instead of trusting the remembered window.
 */
export async function noticeSudoEnd(response: Response) {
  if (response.status !== 403 || until === 0) return;
  const body: unknown = await response
    .clone()
    .json()
    .catch(() => undefined);
  if (
    typeof body === "object" &&
    body !== null &&
    "code" in body &&
    body.code === "sudo_required"
  ) {
    refused = until;
    publish(null);
  }
}
api.use({
  async onResponse({ response }) {
    await noticeSudoEnd(response);
  },
});
