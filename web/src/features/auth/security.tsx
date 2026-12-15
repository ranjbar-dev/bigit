"use client";
import { NotFound } from "@/features/issues/components";
import { useFormat } from "@/features/shared/format";
import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { usePages, LoadMore } from "@/features/shared/pages";
import { z } from "zod";
import { ShieldCheck, Monitor } from "lucide-react";
import Image from "next/image";
import Link from "next/link";
import { api, read, complete, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Field, Form, Panel, Section, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { AdminArea, Directory } from "@/features/admin/area";
import { useAccount } from "./account";
import { CurrentPassword, sudo } from "./sudo";
import { Passkeys } from "./passkeys";
import { verificationCode } from "./entry";

export function Security() {
  const account = useAccount();
  const [setup, setSetup] = useState<Models["TotpSetup"]>();
  const [codes, setCodes] = useState<string[]>();
  const client = useQueryClient();
  const user = account.data;
  if (!user) return <Loading variant="page" />;
  return (
    <Section
      title="Security"
      description={
        user.enrollment_required
          ? "Two-factor authentication is required. Add a passkey or set up an authenticator app to continue."
          : "Protect your account with two-factor authentication."
      }
    >
      <Panel className="grid max-w-xl gap-5">
        {codes ? (
          <>
            <h2 className="text-lg font-semibold">Save your recovery codes</h2>
            <p>
              Keep these codes somewhere safe. Each one works once, and you
              won’t see them again.
            </p>
            <ul
              aria-label="Recovery codes"
              className="grid gap-2 rounded-lg bg-zinc-100 p-4 font-mono wrap-anywhere sm:grid-cols-2 dark:bg-zinc-900"
            >
              {codes.map((code) => (
                <li key={code}>{code}</li>
              ))}
            </ul>
            <Button
              onClick={() => {
                setCodes(undefined);
              }}
            >
              Done
            </Button>
          </>
        ) : user.totp_enabled ? (
          <div className="flex items-center gap-2 font-medium">
            <ShieldCheck className="text-emerald-600 dark:text-emerald-400" />
            Two-factor authentication is enabled
          </div>
        ) : setup ? (
          <Form
            submit="Enable two-factor authentication"
            onSave={async (fields) => {
              const code = verificationCode.parse(fields.code);
              const result = await read(
                api.POST("/api/v1/user/totp/enable", { body: { code } }),
              );
              setSetup(undefined);
              setCodes(result.recovery_codes);
              client.setQueryData(["user"], {
                ...user,
                totp_enabled: true,
                enrollment_required: false,
              });
              await client.invalidateQueries({ queryKey: ["sessions"] });
            }}
          >
            <p>
              Scan the QR code in your authenticator app, or enter the setup key
              manually.
            </p>
            <Image
              src={
                "data:image/svg+xml;charset=utf-8," +
                encodeURIComponent(setup.qr_svg)
              }
              alt="Authenticator enrollment QR code"
              width={200}
              height={200}
              unoptimized
              className="rounded-lg bg-white p-2"
            />
            <code
              className="rounded-lg border border-line p-3 wrap-anywhere"
              aria-label="Setup key"
            >
              {new URL(setup.otpauth_uri).searchParams.get("secret")}
            </code>
            <Field label="Authentication code">
              <Input
                name="code"
                required
                autoComplete="one-time-code"
                maxLength={6}
                inputMode="numeric"
              />
            </Field>
          </Form>
        ) : (
          <Form
            submit="Set up two-factor authentication"
            onSave={async (fields) => {
              await sudo(fields.password);
              setSetup(await read(api.POST("/api/v1/user/totp/setup")));
            }}
          >
            <h2 className="text-lg font-semibold">Authenticator app</h2>
            <CurrentPassword />
          </Form>
        )}
      </Panel>
      {!setup && !codes && <Passkeys />}
    </Section>
  );
}

const inviteSchema = z.object({
  name: z.string().trim().min(1).max(128),
  username: z
    .string()
    .regex(
      /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}$/,
      "Use letters, numbers, hyphens or underscores. Start with a letter or number.",
    ),
  email: z.email().max(254),
});
/**
 * Admin area → Users → New user (`/-/admin/users/new`): send a single-use invitation.
 * The user list is the default view of `/-/admin/users`; inviting is a secondary action.
 */
export function NewUser() {
  const { data } = useAccount();
  const [created, setCreated] = useState<Models["User"]>();
  if (!data?.is_admin) return <NotFound what="page" />;
  return (
    <Section
      title="New user"
      description="Send a single-use invitation link to a new account."
      actions={
        <Button asChild variant="outline">
          <Link href="/-/admin/users">Back to users</Link>
        </Button>
      }
    >
      <Panel className="max-w-xl">
        {created ? (
          <div role="status" className="grid gap-3">
            <p>Invitation sent to {created.email}.</p>
            <p className="font-mono">User ID {created.id}</p>
            <div className="flex flex-wrap gap-2">
              <Button asChild variant="outline">
                <Link
                  href={
                    "/-/admin/users/" + encodeURIComponent(created.username)
                  }
                >
                  View @{created.username}
                </Link>
              </Button>
              <Button
                variant="outline"
                onClick={() => {
                  setCreated(undefined);
                }}
              >
                Invite another user
              </Button>
            </div>
          </div>
        ) : (
          <Form
            submit="Send invitation"
            onSave={async (fields) => {
              const body = inviteSchema.parse(fields);
              await sudo(fields.password);
              setCreated(await read(api.POST("/api/v1/admin/users", { body })));
            }}
          >
            <Field label="Username">
              <Input
                name="username"
                autoComplete="off"
                required
                maxLength={63}
              />
            </Field>
            <Field label="Name">
              <Input name="name" autoComplete="off" required maxLength={128} />
            </Field>
            <Field label="Email">
              <Input
                name="email"
                type="email"
                autoComplete="off"
                required
                maxLength={254}
              />
            </Field>
            <CurrentPassword />
          </Form>
        )}
      </Panel>
    </Section>
  );
}

export function Sessions() {
  const format = useFormat();
  const sessions = usePages<Models["Session"]>(["sessions"], (query) =>
    api.GET("/api/v1/user/sessions", { params: { query } }),
  );
  return (
    <Section
      title="Active sessions"
      description="Sign out devices you no longer use or recognize."
    >
      {sessions.isPending ? (
        <Loading />
      ) : sessions.isError ? (
        <Retry error={sessions.error} refetch={sessions.refetch} />
      ) : !sessions.items.length ? (
        <p>No active sessions found.</p>
      ) : (
        <Panel className="p-0 sm:p-0">
          <ul className="divide-y divide-line">
            {sessions.items.map((session) => (
              <li
                key={session.id}
                className="flex flex-wrap items-center gap-4 p-5"
              >
                <Monitor className="text-muted" />
                <div className="grid min-w-0 flex-1 gap-1">
                  <span className="font-medium wrap-anywhere">
                    {session.user_agent ?? "Unknown device"}
                  </span>
                  {session.impersonator_id != null && (
                    <span className="font-medium text-amber-800 dark:text-amber-300">
                      Read-only impersonation by administrator #
                      {session.impersonator_id} · Expires{" "}
                      {format.dateTime(session.expires_at)}
                    </span>
                  )}
                  <span className="text-xs text-muted">
                    Last active {format.dateTime(session.last_seen_at)}
                  </span>
                </div>
                {session.current ? (
                  <span className="rounded-full border border-line px-3 py-1 text-xs">
                    Current device
                  </span>
                ) : (
                  <Form
                    submit="Revoke"
                    onSave={async () => {
                      await complete(
                        api.DELETE("/api/v1/user/sessions/{id}", {
                          params: { path: { id: String(session.id) } },
                        }),
                      );
                      await sessions.refetch();
                    }}
                  />
                )}
              </li>
            ))}
          </ul>
          <LoadMore list={sessions} />
        </Panel>
      )}
    </Section>
  );
}
