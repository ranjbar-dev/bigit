"use client";
import { useState } from "react";
import { z } from "zod";
import { toast } from "sonner";
import { ShieldCheck } from "lucide-react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Select } from "@/components/ui/input";
import { Field, Form, Panel, Retry, Section } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import { api, read, type Models } from "@/lib/api/client";

export const LEVELS = [
  {
    value: "watch",
    label: "Watch",
    description: "Receive notifications for all activity.",
  },
  {
    value: "participating",
    label: "Participate",
    description:
      "Receive notifications for threads you participate in or are assigned to.",
  },
  {
    value: "mention",
    label: "On mention",
    description: "Receive notifications only when you are @mentioned.",
  },
  {
    value: "disabled",
    label: "Disabled",
    description: "Turn off all notifications except security messages.",
  },
] as const;
const levelValues = ["watch", "participating", "mention", "disabled"] as const;
export const globalSchema = z.object({
  level: z.enum(levelValues, "Choose a notification level."),
});
export const sourceSchema = z.object({
  level: z.enum([...levelValues, "global"], "Choose a notification level."),
});

type Source = { type: "group" | "project"; id: number };
type Resource = Models["Group"] | Models["Project"];

function settingKey(source?: Source) {
  return source
    ? ["notification_settings", source.type, source.id]
    : ["notification_settings"];
}

export function NotificationSettings() {
  const global = useQuery({
    queryKey: settingKey(),
    queryFn: () => read(api.GET("/api/v1/user/notification_settings")),
  });
  return (
    <Section
      title="Notifications"
      description="Choose which email notifications BiGit sends you."
    >
      <p className="flex items-start gap-2 rounded-lg border border-line bg-panel p-3">
        <ShieldCheck
          aria-hidden="true"
          className="mt-0.5 size-5 shrink-0 text-emerald-600 dark:text-emerald-400"
        />
        <span>
          Security notifications, such as sign-ins, password and email changes,
          and new credentials, are always sent and can’t be turned off.
        </span>
      </p>
      <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
        <div className="grid content-start gap-1.5">
          <h2 className="text-base font-semibold">Global notification level</h2>
          <p className="text-muted">
            Applies to every group and project unless you choose a different
            level for it below.
          </p>
        </div>
        {global.isPending ? (
          <Loading />
        ) : global.isError ? (
          <Retry error={global.error} refetch={global.refetch} />
        ) : (
          <GlobalLevel current={global.data.level} />
        )}
      </Panel>
      <Overrides />
    </Section>
  );
}

function GlobalLevel({ current }: { current: string }) {
  const client = useQueryClient();
  return (
    <Form
      key={current}
      submit="Save notification level"
      className="justify-items-start [&>*]:w-full [&>button]:w-auto"
      onSave={async (fields) => {
        const body = globalSchema.parse(fields);
        client.setQueryData(
          settingKey(),
          await read(api.PUT("/api/v1/user/notification_settings", { body })),
        );
        toast.success("Notification level saved");
      }}
    >
      <fieldset className="grid gap-2">
        <legend className="mb-2 font-medium">Notification level</legend>
        {LEVELS.map(({ value, label, description }) => (
          <label
            key={value}
            className="flex cursor-pointer items-start gap-3 rounded-lg border border-line p-3 has-[:checked]:border-indigo-600 has-[:checked]:bg-indigo-50 dark:has-[:checked]:border-indigo-400 dark:has-[:checked]:bg-indigo-400/10"
          >
            <input
              type="radio"
              name="level"
              value={value}
              defaultChecked={current === value}
              className="mt-0.5 size-4 shrink-0 accent-indigo-600"
            />
            <span className="grid gap-0.5">
              <span className="font-medium">{label}</span>
              <span className="text-xs text-muted">{description}</span>
            </span>
          </label>
        ))}
      </fieldset>
    </Form>
  );
}

function Overrides() {
  const groups = usePages<Models["Group"]>(["group", "list"], (query) =>
    api.GET("/api/v1/groups", { params: { query } }),
  );
  const projects = usePages<Models["Project"]>(["project", "list"], (query) =>
    api.GET("/api/v1/projects", { params: { query } }),
  );
  const member = (item: Resource) => item.access_level > 0;
  const groupItems = groups.items.filter(member);
  const projectItems = projects.items.filter(member);
  const [selected, setSelected] = useState("");
  const [type, rawId] = selected.split(":");
  const source: Source | undefined =
    (type === "group" || type === "project") && rawId
      ? { type, id: Number(rawId) }
      : undefined;
  const sourceItem = source
    ? (source.type === "group" ? groupItems : projectItems).find(
        (item) => item.id === source.id,
      )
    : undefined;
  return (
    <Panel className="grid gap-6 lg:grid-cols-[16rem_minmax(0,1fr)]">
      <div className="grid content-start gap-1.5">
        <h2 className="text-base font-semibold">Groups and projects</h2>
        <p className="text-muted">
          Choose a different level for a group or project you’re a member of.
        </p>
      </div>
      {groups.isPending || projects.isPending ? (
        <Loading />
      ) : groups.isError ? (
        <Retry error={groups.error} refetch={groups.refetch} />
      ) : projects.isError ? (
        <Retry error={projects.error} refetch={projects.refetch} />
      ) : !groupItems.length && !projectItems.length ? (
        <p className="text-muted">
          You aren’t a member of any groups or projects yet. The global level
          applies everywhere.
        </p>
      ) : (
        <div className="grid max-w-xl min-w-0 gap-5">
          <Field label="Group or project">
            <Select
              value={selected}
              onChange={(e) => {
                setSelected(e.currentTarget.value);
              }}
            >
              <option value="">Select a group or project</option>
              {groupItems.length > 0 && (
                <optgroup label="Groups">
                  {groupItems.map((item) => (
                    <option key={item.id} value={"group:" + String(item.id)}>
                      {item.full_path}
                    </option>
                  ))}
                </optgroup>
              )}
              {projectItems.length > 0 && (
                <optgroup label="Projects">
                  {projectItems.map((item) => (
                    <option key={item.id} value={"project:" + String(item.id)}>
                      {item.full_path}
                    </option>
                  ))}
                </optgroup>
              )}
            </Select>
          </Field>
          {(groups.hasNextPage || projects.hasNextPage) && (
            <div className="flex flex-wrap gap-2">
              <LoadMore list={groups} />
              <LoadMore list={projects} />
            </div>
          )}
          {source && sourceItem && (
            <SourceLevel
              key={selected}
              source={source}
              name={sourceItem.full_path}
            />
          )}
        </div>
      )}
    </Panel>
  );
}

function SourceLevel({ source, name }: { source: Source; name: string }) {
  const client = useQueryClient();
  const setting = useQuery({
    queryKey: settingKey(source),
    queryFn: () =>
      read(
        api.GET("/api/v1/user/notification_settings", {
          params: { query: { source_type: source.type, source_id: source.id } },
        }),
      ),
  });
  if (setting.isPending) return <Loading />;
  if (setting.isError)
    return <Retry error={setting.error} refetch={setting.refetch} />;
  return (
    <Form
      key={setting.data.level}
      submit={"Save level for " + name}
      className="justify-items-start [&>*]:w-full [&>button]:w-auto"
      onSave={async (fields) => {
        const { level } = sourceSchema.parse(fields);
        client.setQueryData(
          settingKey(source),
          await read(
            api.PUT("/api/v1/user/notification_settings", {
              body: { level, source_type: source.type, source_id: source.id },
            }),
          ),
        );
        toast.success("Notification level saved for " + name);
      }}
    >
      <Field label={"Notification level for " + name}>
        <Select name="level" defaultValue={setting.data.level}>
          <option value="global">Global (use your global level)</option>
          {LEVELS.map(({ value, label }) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </Select>
      </Field>
    </Form>
  );
}
