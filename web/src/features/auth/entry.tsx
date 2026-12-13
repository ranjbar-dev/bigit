"use client";
import { useState, useEffect, useRef, type ReactNode } from "react";
import { PasskeyLogin } from "./passkeys";
import Link from "next/link";
import { z } from "zod";
import { useForm } from "react-hook-form";
import { zodResolver } from "@hookform/resolvers/zod";
import { LockKeyhole } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { api, read, complete, type Models } from "@/lib/api/client";
import { Alert, describeFailure, Field, Form } from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";

export function safeNext(value: string | null) {
  if (
    !value ||
    !/^\/(?!\/)/.test(value) ||
    value.includes("\\") ||
    /[\s%]/.test(value)
  )
    return "/";
  return value;
}

function finish(auth: Models["AuthState"]) {
  const next = safeNext(new URLSearchParams(location.search).get("next"));
  try {
    if (auth.mfa_required)
      sessionStorage.setItem("bigit:mfa-methods", auth.mfa_methods.join(","));
    else sessionStorage.removeItem("bigit:mfa-methods");
  } catch {
    // Storage restrictions should not prevent authentication.
  }
  if (auth.mfa_required) {
    location.replace(
      next === "/"
        ? "/login/2fa"
        : "/login/2fa?next=" + encodeURIComponent(next),
    );
  } else {
    location.replace(next);
  }
}

function Card({
  title,
  subtitle,
  children,
}: {
  title: string;
  subtitle: string;
  children: ReactNode;
}) {
  return (
    <section
      aria-labelledby="heading"
      className="grid w-full max-w-[410px] gap-6 rounded-2xl border border-line bg-panel p-6 shadow-sm sm:p-9"
    >
      <div className="flex size-12 items-center justify-center rounded-xl bg-indigo-50 text-accent dark:bg-indigo-400/10">
        <LockKeyhole aria-hidden />
      </div>
      <div>
        <h1 id="heading" className="text-2xl font-semibold tracking-tight">
          {title}
        </h1>
        <p className="mt-2 leading-relaxed text-muted">{subtitle}</p>
      </div>
      {children}
    </section>
  );
}
const loginSchema = z.object({
  login: z.string().trim().min(1).max(254),
  password: z.string().min(1).max(128),
});
export function SignIn() {
  const {
    register,
    handleSubmit,
    formState: { errors, isSubmitting },
    setError,
  } = useForm<Models["Login"]>({ resolver: zodResolver(loginSchema) });
  const hydrated = useHydrated();
  const submit = handleSubmit(async (body) => {
    try {
      finish(await read(api.POST("/api/v1/auth/login", { body })));
    } catch (error) {
      setError("root", { message: describeFailure(error) });
    }
  });
  return (
    <Card
      title="Sign in to BiGit"
      subtitle="New to this instance? Use the invitation link in your email to set up your account."
    >
      <form
        method="post"
        className="grid gap-5"
        onSubmit={(e) => {
          void submit(e);
        }}
      >
        <Field label="Username or email">
          <Input
            autoComplete="username"
            required
            maxLength={254}
            aria-invalid={Boolean(errors.login)}
            {...register("login")}
          />
        </Field>
        <Field label="Password">
          <Input
            type="password"
            autoComplete="current-password"
            required
            maxLength={128}
            aria-invalid={Boolean(errors.password)}
            {...register("password")}
          />
        </Field>
        {(errors.login || errors.password) && (
          <Alert>Enter your username or email and password.</Alert>
        )}
        {errors.root?.message && <Alert>{errors.root.message}</Alert>}
        <Button type="submit" disabled={isSubmitting || !hydrated}>
          {isSubmitting ? "Signing in…" : "Sign in"}
        </Button>
      </form>
      <PasskeyLogin label="Sign in with a passkey" finish={finish} />
      <Link
        href="/password/reset"
        className="text-center text-accent hover:underline"
      >
        Forgot your password?
      </Link>
    </Card>
  );
}

export const verificationCode = z
  .string()
  .trim()
  .regex(/^\d{6}$/, "Enter a six-digit code.");
export function Verify() {
  const [methods, setMethods] = useState<string[]>();
  useEffect(() => {
    try {
      const available = sessionStorage.getItem("bigit:mfa-methods")?.split(",");
      if (available?.some((method) => ["webauthn", "totp"].includes(method)))
        setMethods(available);
    } catch {
      // Without storage, show all supported methods and let the server validate.
    }
  }, []);
  const codes = !methods || methods.includes("totp");
  const passkey = !methods || methods.includes("webauthn");
  const [recovery, setRecovery] = useState(false);
  const label = recovery ? "Recovery code" : "Authentication code";
  return (
    <Card
      title="Two-factor authentication"
      subtitle={
        !codes
          ? "Verify your identity with your registered passkey."
          : recovery
            ? "Enter an unused recovery code. Each code can be used once."
            : "Enter the six-digit code from your authenticator app."
      }
    >
      {codes && (
        <Form
          key={label}
          submit="Verify"
          onSave={async (fields) => {
            const code = (
              recovery ? z.string().trim().min(1).max(128) : verificationCode
            ).parse(fields.code);
            const auth = await read(
              api.POST(
                recovery
                  ? "/api/v1/auth/mfa/recovery"
                  : "/api/v1/auth/mfa/totp",
                { body: { code } },
              ),
            );
            finish(auth);
          }}
        >
          <Field label={label}>
            <Input
              className="font-mono tracking-widest"
              name="code"
              required
              inputMode={recovery ? "text" : "numeric"}
              maxLength={recovery ? 128 : 6}
              autoComplete="one-time-code"
            />
          </Field>
        </Form>
      )}
      {passkey && <PasskeyLogin label="Use a passkey" finish={finish} />}
      {codes && (
        <Button
          variant="ghost"
          onClick={() => {
            setRecovery(!recovery);
          }}
        >
          {recovery ? "Use an authentication code" : "Use a recovery code"}
        </Button>
      )}
      <Link href="/login" className="text-center text-accent hover:underline">
        Back to sign in
      </Link>
    </Card>
  );
}

const acceptance = z
  .object({
    password: z.string().min(12, "Use at least 12 characters.").max(128),
    confirm: z.string(),
  })
  .refine(
    ({ password, confirm }) => password === confirm,
    "Passwords must match.",
  );
export function Accept({ token }: { token: string }) {
  return (
    <Card
      title="Accept invitation"
      subtitle="Choose a password to activate your account."
    >
      <Form
        submit="Accept invitation"
        onSave={async (fields) => {
          const { password } = acceptance.parse(fields);
          finish(
            await read(
              api.POST("/api/v1/auth/invitations/{token}/accept", {
                params: { path: { token } },
                body: { password },
              }),
            ),
          );
        }}
      >
        <NewPasswordFields />
      </Form>
    </Card>
  );
}

function NewPasswordFields() {
  return (
    <>
      <Field
        label="New password"
        hint="Use 12 to 128 characters. Avoid commonly breached passwords."
      >
        <Input
          type="password"
          name="password"
          autoComplete="new-password"
          minLength={12}
          maxLength={128}
          required
        />
      </Field>
      <Field label="Confirm password">
        <Input
          type="password"
          name="confirm"
          autoComplete="new-password"
          required
          maxLength={128}
        />
      </Field>
    </>
  );
}

export function PasswordReset() {
  const token = useRef("");
  const [mode, setMode] = useState<
    "loading" | "request" | "sent" | "change" | "done" | "invalid"
  >("loading");
  useEffect(() => {
    if (token.current) return;
    if (!location.hash) {
      setMode("request");
      return;
    }
    token.current = location.hash.slice(1);
    history.replaceState(null, "", location.pathname);
    setMode(/^[A-Za-z0-9_-]{43}$/.test(token.current) ? "change" : "invalid");
  }, []);
  const subtitle = {
    loading: "Checking your reset link…",
    request: "Enter your account email to request a one-time reset link.",
    sent: "If an account matches this email, a reset link will arrive shortly.",
    change: "Choose a new password. This will sign you out on every device.",
    done: "Your password has been updated. Sign in again to continue.",
    invalid: "This reset link is invalid. Request a new one.",
  }[mode];
  return (
    <Card title="Reset password" subtitle={subtitle}>
      {mode === "request" && (
        <Form
          submit="Send reset link"
          onSave={async (fields) => {
            const email = z.email().max(254).parse(fields.email);
            await complete(
              api.POST("/api/v1/auth/password/forgot", { body: { email } }),
            );
            setMode("sent");
          }}
        >
          <Field label="Email">
            <Input
              type="email"
              required
              maxLength={254}
              name="email"
              autoComplete="email"
            />
          </Field>
        </Form>
      )}
      {mode === "change" && (
        <Form
          submit="Reset password"
          onSave={async (fields) => {
            const { password } = acceptance.parse(fields);
            await complete(
              api.POST("/api/v1/auth/password/reset", {
                body: { token: token.current, password },
              }),
            );
            token.current = "";
            setMode("done");
          }}
        >
          <NewPasswordFields />
        </Form>
      )}
      {mode === "invalid" && (
        <Button
          onClick={() => {
            token.current = "";
            setMode("request");
          }}
        >
          Request another link
        </Button>
      )}
      <Link href="/login" className="text-center text-accent hover:underline">
        Back to sign in
      </Link>
    </Card>
  );
}
