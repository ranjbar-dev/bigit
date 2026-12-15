"use client";
import type { ReactNode } from "react";
import {
  createContext,
  useContext,
  cloneElement,
  useId,
  useState,
  type ReactElement,
} from "react";
import { z } from "zod";
import { ApiFailure } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useHydrated } from "./hydrated";

/** The server's 429 message with its `Retry-After`, e.g. "Too Many Requests. Try again in 12 minutes." */
export function rateLimited(error: ApiFailure) {
  const wait = error.retryAfter;
  const when = !wait
    ? "Wait a few minutes and try again."
    : wait < 90
      ? "Try again in " + String(wait) + (wait === 1 ? " second." : " seconds.")
      : "Try again in " + String(Math.ceil(wait / 60)) + " minutes.";
  return (error.detail ?? "Too many attempts").replace(/\.?$/, ". ") + when;
}

export function describeFailure(error: unknown) {
  if (error instanceof DOMException)
    return error.name === "NotSupportedError"
      ? "Use a browser that supports passkeys over a secure connection."
      : "Passkey verification was cancelled or could not be completed.";
  if (error instanceof z.ZodError)
    return error.issues[0]?.message ?? "Check your entries.";
  if (error instanceof ApiFailure) {
    switch (error.status) {
      case 400:
      case 422:
        return "Check your entries and try again.";
      case 401:
        return "Your credentials or session could not be verified.";
      case 403:
        return "You don’t have permission for this action. You may need to sign in again.";
      case 404:
        return "We couldn’t find that resource.";
      case 409:
        return "This entry already exists.";
      case 413:
        return "That is too large to upload.";
      case 429:
        return rateLimited(error);
    }
  }
  return "Couldn’t reach BiGit. Try again.";
}

export function Alert({ children }: { children: ReactNode }) {
  return (
    <p
      role="alert"
      className="rounded-lg border border-red-500/30 bg-red-500/5 p-3 text-sm text-red-700 dark:text-red-300"
    >
      {children}
    </p>
  );
}

export const ReadOnlySession = createContext(false);
export function Form({
  children,
  submit,
  onSave,
  className,
  describe,
  label,
}: {
  children?: ReactNode;
  submit: string;
  onSave: (values: Record<string, FormDataEntryValue>) => Promise<void>;
  className?: string;
  /** A message for a failure this form knows more about (e.g. a 409), else the default. */
  describe?: (failure: unknown) => string | undefined;
  /** The form's accessible name. */
  label?: string;
}) {
  const readOnly = useContext(ReadOnlySession);
  const hydrated = useHydrated();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  return (
    <form
      method="post"
      aria-label={label}
      onSubmit={(e) => {
        e.preventDefault();
        if (saving || readOnly) return;
        const form = e.currentTarget;
        const fields = Object.fromEntries(new FormData(form));
        setSaving(true);
        setError("");
        void onSave(fields)
          .then(() => {
            form
              .querySelectorAll<HTMLInputElement>('input[type="password"]')
              .forEach((input) => {
                input.value = "";
              });
          })
          .catch((failure: unknown) => {
            setError(describe?.(failure) ?? describeFailure(failure));
          })
          .finally(() => {
            setSaving(false);
          });
      }}
    >
      <fieldset
        disabled={saving || readOnly}
        className={cn("grid min-w-0 gap-5", className)}
      >
        {children}
        {error && <Alert>{error}</Alert>}
        <Button disabled={saving || !hydrated} type="submit">
          {saving ? "Please wait…" : submit}
        </Button>
      </fieldset>
    </form>
  );
}

export function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: ReactElement<{ id?: string; "aria-describedby"?: string }>;
}) {
  const id = useId();
  const hintId = hint ? id + "-hint" : undefined;
  return (
    <div className="grid gap-1.5">
      <label htmlFor={id} className="font-medium">
        {label}
      </label>
      {cloneElement(children, { id, "aria-describedby": hintId })}
      {hint && (
        <p id={hintId} className="text-xs leading-relaxed text-muted">
          {hint}
        </p>
      )}
    </div>
  );
}

export function Section({
  title,
  description,
  children,
  actions,
}: {
  title: string;
  description?: string;
  children: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <section className="grid min-w-0 gap-6">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div className="grid min-w-0 gap-1.5">
          <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere">
            {title}
          </h1>
          {description && (
            <p className="text-muted wrap-anywhere">{description}</p>
          )}
        </div>
        {actions}
      </div>
      {children}
    </section>
  );
}
export function Panel({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "min-w-0 rounded-xl border border-line bg-panel p-5 shadow-xs sm:p-6",
        className,
      )}
    >
      {children}
    </div>
  );
}
export function Skeleton() {
  return (
    <div role="status" className="grid gap-3 motion-safe:animate-pulse">
      <span className="sr-only">Loading</span>
      <div className="h-7 w-44 rounded-md bg-zinc-200 dark:bg-zinc-800" />
      <div className="h-44 rounded-xl bg-zinc-200 dark:bg-zinc-800" />
    </div>
  );
}
export function Retry({
  error,
  refetch,
  heading,
}: {
  error: unknown;
  refetch: () => Promise<unknown>;
  /** The page title when the failure replaces the whole page (an `h1`). */
  heading?: string;
}) {
  return (
    <div className="grid justify-items-start gap-3">
      {heading && <h1 className="text-lg font-semibold">{heading}</h1>}
      <Alert>{describeFailure(error)}</Alert>
      <Button
        variant="outline"
        onClick={() => {
          void refetch();
        }}
      >
        Try again
      </Button>
    </div>
  );
}
