"use client";
import { Loading } from "@/components/ui/spinner";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { z } from "zod";
import { Input, Select } from "@/components/ui/input";
import { NotFound } from "@/features/issues/components";
import { CopyField } from "@/features/content/ui";
import { Field, Form, Panel, Retry, Section } from "@/features/shared/form";
import { LoadMore, usePages } from "@/features/shared/pages";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import { Policy, policyFields } from "@/features/admin/area";
import { navigate } from "@/features/shared/navigate";
import { SettingsBlock, SettingsPage } from "@/features/shared/settings";
import { usePageTitle } from "@/features/shared/title";
import { api, complete, read, type Models } from "@/lib/api/client";
import { AvatarSetting } from "./avatar_setting";
import { conflict, id as numericId, slug } from "./validation";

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

const textarea =
  "min-h-24 w-full rounded-lg border border-zinc-300 bg-panel px-3 py-2 text-base shadow-xs disabled:opacity-60 sm:text-sm dark:border-zinc-600";

function GroupAvatar({ group }: { group: Group }) {
  const cache = useGroupCache();
  const client = useQueryClient();
  const changed = (updated: Group) => {
    cache(updated);
    // The group lists and parent overviews show the avatar too.
    void client.invalidateQueries({ queryKey: ["group"] });
  };
  const params = { path: { id: group.id } };
  return (
    <AvatarSetting
      kind="group"
      entity={group}
      onSave={async (body) => {
        changed(
          await read(api.PUT("/api/v1/groups/{id}/avatar", { params, body })),
        );
      }}
      onRemove={async () => {
        changed(
          await read(api.DELETE("/api/v1/groups/{id}/avatar", { params })),
        );
      }}
    />
  );
}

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

function ConfirmPath({ group }: { group: Group }) {
  return (
    <Field
      label="Confirm group path"
      hint={"Type " + group.full_path + " to confirm."}
    >
      <Input
        name="confirm"
        required
        autoComplete="off"
        spellCheck={false}
        className="font-mono"
      />
    </Field>
  );
}

/** The typed full path, checked before anything is sent. */
export function confirmed(group: Pick<Group, "full_path">, input: unknown) {
  return z
    .string()
    .refine(
      (value) => value === group.full_path,
      "Enter the full group path exactly as shown.",
    )
    .parse(input);
}

/** Groups the caller owns that may become the parent: not the group, its subgroups or its parent. */
export function transferTargets(group: Group, groups: Group[]) {
  return groups.filter(
    (other) =>
      other.access_level >= OWNER &&
      other.id !== group.parent_id &&
      other.full_path !== group.full_path &&
      !other.full_path.startsWith(group.full_path + "/"),
  );
}

const TOP_LEVEL = "top";

function Transfer({ group }: { group: Group }) {
  const cache = useGroupCache();
  const groups = usePages<Group>(["group", "list"], (query) =>
    api.GET("/api/v1/groups", { params: { query } }),
  );
  if (groups.isPending) return <Loading variant="page" />;
  if (groups.isError)
    return <Retry error={groups.error} refetch={groups.refetch} />;
  const targets = transferTargets(group, groups.items);
  const topLevel = group.parent_id != null;
  return (
    <div className="grid max-w-2xl gap-4">
      <h3 className="font-semibold">Transfer group</h3>
      <p className="text-sm text-muted">
        Make this group a subgroup of another group you own, or move it to the
        top level. Its URL changes and members of the new parent group inherit
        access to it. The old URLs redirect to the new ones.
      </p>
      {targets.length || topLevel ? (
        <Form
          label="Transfer group"
          submit="Transfer group"
          describe={conflict(
            "This group can’t be moved there. It may already be in that group, the destination may be one of its subgroups, the result may be more than 10 levels deep, the path may be taken in the destination, or the destination may be less visible than this group.",
          )}
          onSave={async (fields) => {
            const target = z
              .string({ error: "Select a parent group." })
              .min(1, "Select a parent group.")
              .parse(fields.group_id);
            confirmed(group, fields.confirm);
            const moved = await read(
              api.POST("/api/v1/groups/{id}/transfer", {
                params: { path: { id: group.id } },
                body:
                  target === TOP_LEVEL
                    ? {}
                    : { group_id: numericId.parse(target) },
              }),
            );
            cache(moved);
            toast.success("Group '" + moved.name + "' was transferred.");
            navigate("/" + moved.full_path);
          }}
        >
          <Field label="Select parent group">
            <Select name="group_id" defaultValue="" required>
              <option value="" disabled>
                Choose a group
              </option>
              {topLevel && (
                <option value={TOP_LEVEL}>No parent group (top level)</option>
              )}
              {targets.map((target) => (
                <option key={target.id} value={target.id}>
                  {target.full_path}
                </option>
              ))}
            </Select>
          </Field>
          <ConfirmPath group={group} />
        </Form>
      ) : (
        <p>You don’t own another group this group can move to.</p>
      )}
      <LoadMore list={groups} />
    </div>
  );
}

function Delete({ group }: { group: Group }) {
  return (
    <div className="grid max-w-2xl gap-4 rounded-xl border border-red-500/40 p-4">
      <h3 className="font-semibold text-red-700 dark:text-red-300">
        Delete group
      </h3>
      <p className="text-sm">
        This deletes group{" "}
        <strong className="wrap-anywhere">{group.name}</strong> (ID {group.id})
        with all of its subgroups and projects. Owners can restore it within 7
        days; after that it is removed for good.
      </p>
      <Form
        label="Delete group"
        submit="Delete group"
        onSave={async (fields) => {
          const confirm = confirmed(group, fields.confirm);
          await sudo(fields.password);
          await complete(
            api.DELETE("/api/v1/groups/{id}", {
              params: { path: { id: group.id } },
              body: { confirm },
            }),
          );
          navigate("/groups/restore?id=" + String(group.id), {
            replace: true,
          });
        }}
      >
        <ConfirmPath group={group} />
        <CurrentPassword />
      </Form>
    </div>
  );
}

/** `/groups/restore[?id=]`: restore a group deleted within the last 7 days. */
export function GroupRestore({ groupId }: { groupId?: string }) {
  usePageTitle("Restore group");
  return (
    <Section
      title="Restore group"
      description="Owners can restore a deleted group, with its subgroups and projects, within 7 days of deletion."
    >
      <Panel className="max-w-xl">
        {groupId && (
          <p className="mb-5" role="status">
            Save this link or the ID #{groupId} to restore the group later.
          </p>
        )}
        <Form
          submit="Restore group"
          describe={conflict(
            "This group can’t be restored while its parent group is deleted, or while another group uses its path. Restore the parent group first.",
          )}
          onSave={async (fields) => {
            const group = await read(
              api.POST("/api/v1/groups/{id}/restore", {
                params: { path: { id: numericId.parse(fields.id) } },
              }),
            );
            navigate("/" + group.full_path, { replace: true });
          }}
        >
          <Field label="Group ID">
            <Input
              name="id"
              type="number"
              required
              min={1}
              step={1}
              defaultValue={groupId}
            />
          </Field>
        </Form>
      </Panel>
    </Section>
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
        description="Update your group name, description and avatar."
        open
      >
        <div className="grid gap-8">
          <Naming group={group} />
          <GroupAvatar group={group} />
        </div>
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
        description="Change the group URL, transfer the group or delete it."
      >
        <div className="grid gap-8">
          <ChangePath group={group} />
          <Transfer group={group} />
          <Delete group={group} />
        </div>
      </SettingsBlock>
    </SettingsPage>
  );
}
