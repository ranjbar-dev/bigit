"use client";
import { NotFound } from "@/features/issues/components";
import { type ReactNode, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { z } from "zod";
import { api, complete, read, type Models } from "@/lib/api/client";
import { useAccount } from "@/features/auth/account";
import { CurrentPassword, sudo, useElevated } from "@/features/auth/sudo";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Form, Field, Panel, Section, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { usePages, LoadMore } from "@/features/shared/pages";

export function AdminArea({
  title,
  children,
  actions,
}: {
  title: string;
  children: ReactNode;
  actions?: ReactNode;
}) {
  const { data } = useAccount();
  const [confirmed, setOpen] = useState(false);
  const active = useElevated();
  // Once shown, the page stays open; its own requests fail closed if sudo has expired.
  const open = confirmed || active;
  if (!data?.is_admin) return <NotFound what="page" />;
  return (
    <Section title={title} actions={actions}>
      {open ? (
        children
      ) : (
        <Panel className="max-w-xl">
          <Form
            submit="Continue"
            onSave={async (fields) => {
              await sudo(fields.password);
              setOpen(true);
            }}
          >
            <CurrentPassword />
          </Form>
        </Panel>
      )}
    </Section>
  );
}

const actions = {
  Impersonate: "/api/v1/admin/users/{id}/impersonate",
  Block: "/api/v1/admin/users/{id}/block",
  Unblock: "/api/v1/admin/users/{id}/unblock",
  "Reset two-factor authentication": "/api/v1/admin/users/{id}/reset_2fa",
} as const;
type Action = keyof typeof actions;
export function Directory() {
  const { data: me } = useAccount();
  const users = usePages<Models["AdminUser"]>(["admin", "users"], (query) =>
    api.GET("/api/v1/admin/users", { params: { query } }),
  );
  const [confirm, setConfirm] = useState<{ id: number; action: Action }>();
  const [message, setMessage] = useState("");
  if (users.error) return <Retry error={users.error} refetch={users.refetch} />;
  if (users.isPending) return <Loading variant="page" />;
  return (
    <Panel>
      {message && <p role="status">{message}</p>}
      <ul className="divide-y divide-line">
        {users.items.map((user) => {
          const choices: Action[] =
            user.state === "blocked"
              ? ["Unblock"]
              : user.state === "active"
                ? ["Block", "Reset two-factor authentication"]
                : [];
          if (
            me?.is_admin &&
            !me.impersonator_id &&
            user.state === "active" &&
            !user.is_admin &&
            user.id !== me.id
          )
            choices.push("Impersonate");
          return (
            <li key={user.id} className="grid gap-3 py-4">
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="min-w-0 wrap-anywhere">
                  <strong>{user.name}</strong> @{user.username} · #{user.id}
                  <p className="text-muted">
                    {user.email} · {user.state}
                    {user.is_admin ? " · Administrator" : ""}
                    {user.totp_enabled ? " · TOTP enabled" : ""}
                  </p>
                </div>
                {user.id !== me?.id && (
                  <div className="flex flex-wrap gap-2">
                    {choices.map((action) => (
                      <Button
                        variant="outline"
                        key={action}
                        onClick={() => {
                          setConfirm({ id: user.id, action });
                          setMessage("");
                        }}
                      >
                        {action}
                      </Button>
                    ))}
                  </div>
                )}
              </div>
              {confirm?.id === user.id && choices.includes(confirm.action) && (
                <Form
                  key={confirm.action}
                  submit={
                    confirm.action === "Impersonate"
                      ? "Start read-only session"
                      : "Confirm " + confirm.action.toLowerCase()
                  }
                  onSave={async () => {
                    await complete(
                      api.POST(actions[confirm.action], {
                        params: { path: { id: user.id } },
                      }),
                    );
                    if (confirm.action === "Impersonate") {
                      location.replace("/");
                      return;
                    }
                    setMessage("Account updated for @" + user.username + ".");
                    setConfirm(undefined);
                    await users.refetch();
                  }}
                >
                  {confirm.action === "Impersonate" ? (
                    <div className="grid gap-2 rounded-lg border border-amber-500/50 bg-amber-500/10 p-4">
                      <strong>Impersonate @{user.username}?</strong>
                      <p>
                        This replaces your administrator session with read-only
                        access until sudo expires, for at most 10 minutes. The
                        action is audited and visible in the user’s sessions.
                      </p>
                      <p>
                        Sign out to end impersonation. You’ll need to sign in
                        again as an administrator.
                      </p>
                    </div>
                  ) : (
                    <p>
                      {confirm.action} for @{user.username}?
                    </p>
                  )}
                  <Button
                    variant="ghost"
                    type="button"
                    onClick={() => {
                      setConfirm(undefined);
                    }}
                  >
                    Cancel
                  </Button>
                </Form>
              )}
            </li>
          );
        })}
      </ul>
      <LoadMore list={users} />
    </Panel>
  );
}

export const policyFields = z.object({
  require_2fa: z.enum(["yes", "no"]).transform((value) => value === "yes"),
  grace_days: z.coerce.number().int().min(0).max(30),
});
export function Policy({ value }: { value?: Models["GroupSecurity"] }) {
  return (
    <>
      <Field label="Two-factor authentication">
        <Select
          name="require_2fa"
          defaultValue={value ? (value.require_2fa ? "yes" : "no") : ""}
          required
        >
          <option value="" disabled>
            Choose a policy
          </option>
          <option value="yes">Required</option>
          <option value="no">Optional</option>
        </Select>
      </Field>
      <Field
        label="Grace period in days"
        hint="Choose 0 to require immediate enrollment, or allow up to 30 days."
      >
        <Input
          type="number"
          min={0}
          max={30}
          defaultValue={value?.grace_days}
          name="grace_days"
          required
        />
      </Field>
    </>
  );
}
export function InstanceSettings() {
  const settings = useQuery({
    queryKey: ["admin", "settings"],
    queryFn: () => read(api.GET("/api/v1/admin/settings")),
  });
  const [saved, setSaved] = useState(false);
  if (settings.error)
    return <Retry error={settings.error} refetch={settings.refetch} />;
  if (!settings.data) return <Loading variant="page" />;
  return (
    <Panel className="max-w-xl">
      <Form
        submit="Save changes"
        onSave={async (fields) => {
          setSaved(false);
          const body = policyFields
            .extend({ default_visibility: z.enum(["private", "internal"]) })
            .parse(fields);
          await read(api.PUT("/api/v1/admin/settings", { body }));
          await settings.refetch();
          setSaved(true);
        }}
      >
        <Field label="Default project visibility">
          <Select
            name="default_visibility"
            defaultValue={settings.data.default_visibility}
          >
            <option value="private">Private</option>
            <option value="internal">Internal</option>
          </Select>
        </Field>
        <Policy value={settings.data} />
        {saved && <p role="status">Settings saved.</p>}
      </Form>
    </Panel>
  );
}
