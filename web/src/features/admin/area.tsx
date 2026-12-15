"use client";
import { NotFound } from "@/features/issues/components";
import { type ReactNode, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { z } from "zod";
import { api, read, type Models } from "@/lib/api/client";
import { useAccount } from "@/features/auth/account";
import { CurrentPassword, sudo, useElevated } from "@/features/auth/sudo";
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
