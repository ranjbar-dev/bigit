"use client";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { z } from "zod";
import { Input } from "@/components/ui/input";
import { NotFound } from "@/features/issues/components";
import { CopyField } from "@/features/content/ui";
import { Field, Form } from "@/features/shared/form";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import { Policy, policyFields } from "@/features/admin/area";
import { navigate } from "@/features/shared/navigate";
import { SettingsBlock, SettingsPage } from "@/features/shared/settings";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { slug } from "./validation";

type Group = Models["Group"];

export const OWNER = 50;

/** GitLab's group description: plain text, at most 2,000 characters. */
export const groupNaming = z.object({
  name: z
    .string()
    .trim()
    .min(1, "Enter a group name.")
    .max(128, "The group name can be at most 128 characters."),
  description: z
    .string()
    .max(2000, "The description can be at most 2,000 characters.")
    .refine(
      (value) => !/[\u0000-\u0009\u000b-\u001f\u007f]/.test(value),
      "Remove control characters from the description.",
    ),
});

/** The group in the shell's cache (sidebar, header) and in this page. */
export function useGroupCache() {
  const client = useQueryClient();
  return (group: Group) => {
    client.setQueryData(["resource", group.full_path], group);
  };
}

function conflict(message: string) {
  return (failure: unknown) =>
    failure instanceof ApiFailure && failure.status === 409
      ? (failure.detail ?? message)
      : undefined;
}

const textarea =
  "min-h-24 w-full rounded-lg border border-zinc-300 bg-panel px-3 py-2 text-base shadow-xs disabled:opacity-60 sm:text-sm dark:border-zinc-600";

function Naming({ group }: { group: Group }) {
  const cache = useGroupCache();
  return (
    <Form
      label="Naming"
      submit="Save changes"
      className="max-w-2xl"
      onSave={async (fields) => {
        const value = groupNaming.parse(fields);
        const body: Models["UpdateGroup"] = {};
        if (value.name !== group.name) body.name = value.name;
        if (value.description !== (group.description ?? ""))
          body.description = value.description;
        if (!Object.keys(body).length) {
          toast.success("No changes to save.");
          return;
        }
        const updated = await read(
          api.PATCH("/api/v1/groups/{id}", {
            params: { path: { id: group.id } },
            body,
          }),
        );
        cache(updated);
        toast.success("Group '" + updated.name + "' was updated.");
      }}
    >
      <Field label="Group name">
        <Input
          name="name"
          required
          maxLength={128}
          autoComplete="off"
          defaultValue={group.name}
        />
      </Field>
      <CopyField label="Group ID" value={String(group.id)} />
      <Field
        label="Group description (optional)"
        hint="Plain text, up to 2,000 characters."
      >
        <textarea
          name="description"
          rows={4}
          maxLength={2000}
          className={textarea}
          defaultValue={group.description ?? ""}
        />
      </Field>
    </Form>
  );
}

function Permissions({ group }: { group: Group }) {
  const cache = useGroupCache();
  return (
    <Form
      label="Permissions and group features"
      submit="Save changes"
      className="max-w-2xl"
      onSave={async (fields) => {
        const body = policyFields.parse(fields);
        if (
          body.require_2fa === group.require_2fa &&
          body.grace_days === group.grace_days
        ) {
          toast.success("No changes to save.");
          return;
        }
        await sudo(fields.password);
        const updated = await read(
          api.PATCH("/api/v1/groups/{id}", {
            params: { path: { id: group.id } },
            body,
          }),
        );
        cache(updated);
        toast.success("Group policy updated.");
      }}
    >
      <p className="text-sm text-muted">
        Require every member of this group, its subgroups and its projects to
        set up two-factor authentication. Members without it are sent to their
        security settings when the grace period ends.
      </p>
      <Policy value={group} />
      <CurrentPassword />
    </Form>
  );
}

function ChangePath({ group }: { group: Group }) {
  const cache = useGroupCache();
  const segments = group.full_path.split("/");
  const current = segments.at(-1) ?? "";
  const parent = segments.slice(0, -1).join("/");
  return (
    <Form
      label="Change group URL"
      submit="Change group URL"
      className="max-w-2xl"
      describe={conflict(
        "That path is already taken. Choose another group URL.",
      )}
      onSave={async (fields) => {
        const path = slug.parse(fields.path);
        if (path === current) {
          toast.success("No changes to save.");
          return;
        }
        const updated = await read(
          api.PATCH("/api/v1/groups/{id}", {
            params: { path: { id: group.id } },
            body: { path },
          }),
        );
        cache(updated);
        toast.success("Group URL changed.");
        navigate("/" + updated.full_path + "/-/settings/general");
      }}
    >
      <h3 className="font-semibold">Change group URL</h3>
      <p
        role="note"
        className="rounded-lg border border-amber-500/40 bg-amber-500/5 p-3 text-sm"
      >
        Changing the group URL changes the URL of every subgroup and project in
        it. The old URLs redirect to the new ones, but update your local
        repositories&rsquo; remotes and any links you keep elsewhere.
      </p>
      <Field
        label="Group URL"
        hint={
          (parent ? "/" + parent + "/" : "/") +
          "… Use lowercase letters, numbers, hyphens and underscores."
        }
      >
        <Input
          name="path"
          required
          maxLength={63}
          spellCheck={false}
          autoComplete="off"
          className="font-mono"
          defaultValue={current}
        />
      </Field>
    </Form>
  );
}

/** `/<group>/-/settings/general` (GitLab: Group > Settings > General), Owners only. */
export function GroupGeneralSettings({ group }: { group: Group }) {
  if (group.access_level < OWNER) return <NotFound what="page" />;
  return (
    <SettingsPage path={group.full_path} page="General">
      <SettingsBlock
        id="naming"
        title="Naming"
        description="Update your group name and description."
        open
      >
        <Naming group={group} />
      </SettingsBlock>
      <SettingsBlock
        id="permissions"
        title="Permissions and group features"
        description="Configure security settings for this group."
      >
        <Permissions group={group} />
      </SettingsBlock>
      <SettingsBlock
        id="advanced"
        title="Advanced"
        description="Change the group URL."
      >
        <ChangePath group={group} />
      </SettingsBlock>
    </SettingsPage>
  );
}
