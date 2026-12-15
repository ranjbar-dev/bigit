"use client";
import { useContext, useId, useState } from "react";
import Link from "next/link";
import { z } from "zod";
import { toast } from "sonner";
import { useForm, type UseFormRegisterReturn } from "react-hook-form";
import { zodResolver } from "@hookform/resolvers/zod";
import { CheckCircle2 } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import {
  Alert,
  Panel,
  ReadOnlySession,
  Section,
  describeFailure,
} from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, ApiFailure, complete, type Models } from "@/lib/api/client";
import { useHydrated } from "@/features/shared/hydrated";

export const passwordSchema = z
  .object({
    current_password: z
      .string()
      .min(1, "Enter your current password.")
      .max(128, "Use 128 characters or fewer."),
    new_password: z
      .string()
      .min(12, "Use at least 12 characters.")
      .max(128, "Use 128 characters or fewer."),
    confirm: z.string(),
  })
  .refine(({ new_password, confirm }) => new_password === confirm, {
    path: ["confirm"],
    error: "Passwords must match.",
  })
  .refine(
    ({ current_password, new_password }) => current_password !== new_password,
    {
      path: ["new_password"],
      error: "Choose a password that differs from your current one.",
    },
  );
type Values = z.infer<typeof passwordSchema>;
const EMPTY: Values = { current_password: "", new_password: "", confirm: "" };

/** GitLab's "User settings → Password" page. */
export function PasswordSettings() {
  const user = useAccount().data;
  if (!user) return <Loading variant="page" />;
  return (
    <Section
      title="Password"
      description="After a successful password update, you stay signed in here and every other session is signed out."
    >
      <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <div className="grid content-start gap-1.5">
          <h2 className="text-base font-semibold">Change your password</h2>
          <p className="text-muted">
            We’ll email @{user.username} to confirm the change.
          </p>
        </div>
        <ChangePasswordForm user={user} />
      </Panel>
    </Section>
  );
}

export function ChangePasswordForm({ user }: { user: Models["User"] }) {
  const client = useQueryClient();
  const readOnly = useContext(ReadOnlySession) || user.impersonator_id != null;
  const enrolling = user.enrollment_required;
  const hydrated = useHydrated();
  const [changed, setChanged] = useState(false);
  const {
    register,
    handleSubmit,
    reset,
    setValue,
    setError,
    formState: { errors, isSubmitting },
  } = useForm<Values>({
    resolver: zodResolver(passwordSchema),
    defaultValues: EMPTY,
  });
  const submit = handleSubmit(async ({ current_password, new_password }) => {
    setChanged(false);
    try {
      await complete(
        api.PUT("/api/v1/user/password", {
          body: { current_password, new_password },
        }),
      );
    } catch (failure) {
      const status = failure instanceof ApiFailure ? failure.status : 0;
      // Never keep a rejected secret in the form.
      if (status === 403) setValue("current_password", "");
      if (status === 400)
        for (const name of ["new_password", "confirm"] as const)
          setValue(name, "");
      if (status === 403)
        setError(
          "current_password",
          { message: "Your current password is incorrect." },
          { shouldFocus: true },
        );
      else if (status === 400)
        setError(
          "new_password",
          {
            message:
              "This password can’t be used. It may appear in a list of breached passwords. Choose a different one.",
          },
          { shouldFocus: true },
        );
      else setError("root", { message: describeFailure(failure) });
      return;
    }
    reset(EMPTY);
    setChanged(true);
    toast.success("Password updated");
    // The session was rotated and other sessions were revoked.
    await client.invalidateQueries({ queryKey: ["sessions"] });
  });
  if (readOnly || enrolling)
    return (
      <div className="grid max-w-xl content-start gap-3">
        <p role="note" className="text-muted">
          {readOnly
            ? "The password can’t be changed in a read-only impersonation session."
            : "Set up two-factor authentication before you change your password."}
        </p>
        {enrolling && !readOnly && (
          <Button asChild variant="outline" className="w-fit">
            <Link href="/-/profile/security">Go to Security</Link>
          </Button>
        )}
      </div>
    );
  return (
    <form
      method="post"
      noValidate
      className="grid max-w-xl min-w-0 content-start gap-5"
      onSubmit={(e) => {
        void submit(e);
      }}
    >
      {changed && (
        <p
          role="status"
          className="flex items-center gap-2 rounded-lg border border-emerald-500/30 bg-emerald-500/5 p-3 text-emerald-800 dark:text-emerald-300"
        >
          <CheckCircle2 aria-hidden="true" className="size-5 shrink-0" />
          Your password was updated. Other sessions were signed out.
        </p>
      )}
      <fieldset disabled={isSubmitting} className="grid min-w-0 gap-5">
        <PasswordField
          label="Current password"
          autoComplete="current-password"
          error={errors.current_password?.message}
          {...register("current_password")}
        />
        <PasswordField
          label="New password"
          hint="Use 12 to 128 characters. Avoid commonly breached passwords."
          autoComplete="new-password"
          error={errors.new_password?.message}
          {...register("new_password")}
        />
        <PasswordField
          label="Password confirmation"
          autoComplete="new-password"
          error={errors.confirm?.message}
          {...register("confirm")}
        />
        {errors.root?.message && <Alert>{errors.root.message}</Alert>}
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          <Button type="submit" disabled={isSubmitting || !hydrated}>
            {isSubmitting ? "Saving…" : "Save password"}
          </Button>
          <Link
            href="/password/reset"
            className="text-accent underline underline-offset-2"
          >
            I forgot my password
          </Link>
        </div>
      </fieldset>
    </form>
  );
}

function PasswordField({
  label,
  hint,
  error,
  ...input
}: {
  label: string;
  hint?: string;
  error?: string;
  autoComplete: string;
} & UseFormRegisterReturn) {
  const id = useId();
  const hintId = hint ? id + "-hint" : undefined;
  const errorId = error ? id + "-error" : undefined;
  const describedBy = [hintId, errorId].filter(Boolean).join(" ");
  return (
    <div className="grid gap-1.5">
      <label htmlFor={id} className="font-medium">
        {label}
      </label>
      <Input
        id={id}
        type="password"
        maxLength={128}
        required
        aria-invalid={Boolean(error)}
        aria-describedby={describedBy || undefined}
        {...input}
      />
      {hint && (
        <p id={hintId} className="text-xs leading-relaxed text-muted">
          {hint}
        </p>
      )}
      {error && (
        <p id={errorId} className="text-xs text-red-700 dark:text-red-300">
          {error}
        </p>
      )}
    </div>
  );
}
