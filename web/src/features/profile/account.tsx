"use client";
import { useEffect, useState } from "react";
import Link from "next/link";
import { z } from "zod";
import { toast } from "sonner";
import { CheckCircle2, MailCheck, XCircle } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import { Field, Form, Panel, Section } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, ApiFailure, complete } from "@/lib/api/client";

const FRAGMENT = /^#confirm_email=([A-Za-z0-9_-]{16,256})$/;

/**
 * Reads a `#confirm_email=TOKEN` fragment and removes it from the address bar
 * (and history) before anything else can observe or share it.
 */
export function takeConfirmationToken() {
  const { hash, pathname, search } = window.location;
  if (!hash.startsWith("#confirm_email=")) return undefined;
  history.replaceState(history.state, "", pathname + search);
  return FRAGMENT.exec(hash)?.[1] ?? "";
}

export const emailSchema = z.object({
  email: z
    .email("Enter a valid email address.")
    .max(254, "Use 254 characters or fewer."),
});

type Confirmation = "pending" | "confirmed" | "failed";

export function AccountSettings() {
  const account = useAccount();
  const client = useQueryClient();
  const [confirmation, setConfirmation] = useState<Confirmation>();
  const [requested, setRequested] = useState<string>();
  useEffect(() => {
    function confirm() {
      const token = takeConfirmationToken();
      if (token === undefined) return;
      if (!token) {
        setConfirmation("failed");
        return;
      }
      setConfirmation("pending");
      complete(
        api.POST("/api/v1/user/email/confirm", { body: { token } }),
      ).then(
        async () => {
          setConfirmation("confirmed");
          setRequested(undefined);
          toast.success("Email address updated");
          await client.invalidateQueries({ queryKey: ["user"] });
        },
        () => {
          setConfirmation("failed");
        },
      );
    }
    confirm();
    // The link can also be opened while this page is already showing, which
    // only changes the fragment and does not remount the page.
    window.addEventListener("hashchange", confirm);
    return () => {
      window.removeEventListener("hashchange", confirm);
    };
  }, [client]);
  const user = account.data;
  if (!user) return <Loading variant="page" />;
  return (
    <Section
      title="Account"
      description={
        "Manage the email address and password for @" + user.username + "."
      }
    >
      {confirmation && <ConfirmationStatus state={confirmation} />}
      <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <div className="grid content-start gap-1.5">
          <h2 className="text-base font-semibold">Email</h2>
          <p className="text-muted">
            BiGit sends notifications and password reset links to this address.
          </p>
        </div>
        <div className="grid max-w-xl min-w-0 gap-5">
          <dl className="grid gap-1">
            <dt className="font-medium">Current email</dt>
            <dd className="wrap-anywhere text-muted">{user.email}</dd>
          </dl>
          {requested ? (
            <div
              role="status"
              className="grid gap-3 rounded-lg border border-line bg-zinc-50 p-4 dark:bg-zinc-900"
            >
              <p className="flex items-center gap-2 font-medium">
                <MailCheck aria-hidden="true" className="size-5 text-accent" />
                Check your new inbox
              </p>
              <p className="wrap-anywhere text-muted">
                If <strong className="text-current">{requested}</strong> can be
                used, we sent it a confirmation link. Open the link in this
                browser while signed in as @{user.username} within 30 minutes.
                Your current address stays active until then.
              </p>
              <Button
                variant="outline"
                className="w-fit"
                onClick={() => {
                  setRequested(undefined);
                }}
              >
                Use a different address
              </Button>
            </div>
          ) : (
            <Form
              submit="Send confirmation link"
              className="justify-items-start [&>*]:w-full [&>button]:w-auto"
              onSave={async (fields) => {
                const { email } = emailSchema.parse(fields);
                await sudo(fields.password);
                try {
                  await complete(
                    api.POST("/api/v1/user/email", { body: { email } }),
                  );
                } catch (failure) {
                  // Never reveal whether another account uses the address.
                  if (!(
                    failure instanceof ApiFailure && failure.status === 409
                  ))
                    throw failure;
                }
                setRequested(email);
              }}
            >
              <Field
                label="New email"
                hint="We’ll send a confirmation link to the new address."
              >
                <Input
                  name="email"
                  type="email"
                  required
                  maxLength={254}
                  autoComplete="email"
                />
              </Field>
              <CurrentPassword />
            </Form>
          )}
        </div>
      </Panel>
      <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <div className="grid content-start gap-1.5">
          <h2 className="text-base font-semibold">Password</h2>
          <p className="text-muted">
            Changing your password signs out every other session.
          </p>
        </div>
        <div className="grid max-w-xl content-start gap-3">
          <p>
            Change your password with your current one, or reset it by email if
            you forgot it.
          </p>
          <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
            <Button asChild variant="outline" className="w-fit">
              <Link href="/-/profile/password">Change password</Link>
            </Button>
            <Link
              href="/password/reset"
              className="text-accent underline underline-offset-2"
            >
              I forgot my password
            </Link>
          </div>
          <p className="text-xs text-muted">
            Manage two-factor authentication and passkeys on the{" "}
            <Link
              href="/-/profile/security"
              className="text-accent underline underline-offset-2"
            >
              Security
            </Link>{" "}
            page.
          </p>
        </div>
      </Panel>
    </Section>
  );
}

function ConfirmationStatus({ state }: { state: Confirmation }) {
  if (state === "pending")
    return (
      <p role="status" className="text-muted">
        Confirming your new email address…
      </p>
    );
  if (state === "confirmed")
    return (
      <p
        role="status"
        className="flex items-center gap-2 rounded-lg border border-emerald-500/30 bg-emerald-500/5 p-3 text-emerald-800 dark:text-emerald-300"
      >
        <CheckCircle2 aria-hidden="true" className="size-5 shrink-0" />
        Your email address has been updated.
      </p>
    );
  return (
    <p
      role="alert"
      className="flex items-start gap-2 rounded-lg border border-red-500/30 bg-red-500/5 p-3 text-red-700 dark:text-red-300"
    >
      <XCircle aria-hidden="true" className="mt-0.5 size-5 shrink-0" />
      This confirmation link is invalid or has expired, or it belongs to a
      different account. Sign in as the account that requested the change, or
      request a new link below.
    </p>
  );
}
