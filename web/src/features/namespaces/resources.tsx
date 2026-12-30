"use client";
import { EntityAvatar, UserAvatar } from "@/features/shared/avatar";
import { NotFound } from "@/features/issues/components";
import dynamic from "next/dynamic";
import { useState, useEffect, useId, Suspense } from "react";
import { useAccount } from "@/features/auth/account";
import { Settings } from "./settings";
import { GroupChildren, useDebounced } from "./group_children";
import { ResourceList, roles, type Resource } from "./list";
import { useLiveProjects } from "./live";
import { NamespaceSelect, ownNamespace } from "./namespace_select";
import { projectSchema, id } from "./validation";
import { planningRoute } from "@/features/issues/model";
import { mergeRequestRoute } from "@/features/merge_requests/model";
import { ciRoute } from "@/features/ci/model";
import { aiRoute } from "@/features/ai/model";
import { registryRoute } from "@/features/registry/model";
import { webhooksRoute } from "@/features/webhooks/model";
import { contentRoute } from "@/features/content/routes";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { pickerInvalidations, type PickerUser } from "@/features/users/queries";
import { UserPicker } from "@/features/users/user-picker";
import { ChevronRight, FolderPlus, Plus, SearchX, Users } from "lucide-react";
import Link from "next/link";
import { z } from "zod";
import { api, ApiFailure, read, complete, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Select, Input } from "@/components/ui/input";
import { Field, Form, Section, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { usePages, LoadMore } from "@/features/shared/pages";
import { SettingsPage } from "@/features/shared/settings";
import { titlePath, usePageTitle } from "@/features/shared/title";
import { profileHref } from "@/features/people/model";
import { useFormat } from "@/features/shared/format";
import { cn } from "@/lib/utils";

const Repository = dynamic(
  () =>
    import("@/features/repository/repository").then(
      (module) => module.Repository,
    ),
  { loading: () => <Loading variant="page" /> },
);
const Planning = dynamic(
  () => import("@/features/issues/planning").then((module) => module.Planning),
  { loading: () => <Loading variant="page" /> },
);
const MergeRequests = dynamic(
  () =>
    import("@/features/merge_requests/pages").then(
      (module) => module.MergeRequests,
    ),
  { loading: () => <Loading variant="page" /> },
);
const ProjectTokens = dynamic(
  () =>
    import("@/features/repository/tokens").then(
      (module) => module.ProjectTokens,
    ),
  { loading: () => <Loading variant="page" /> },
);
const GroupMergeRequestList = dynamic(
  () => import("./group_lists").then((module) => module.GroupMergeRequestList),
  { loading: () => <Loading variant="page" /> },
);
const CiPages = dynamic(
  () => import("@/features/ci/pages").then((module) => module.CiPages),
  { loading: () => <Loading variant="page" /> },
);
const GroupCiPages = dynamic(
  () => import("@/features/ci/pages").then((module) => module.GroupCiPages),
  { loading: () => <Loading variant="page" /> },
);
const AiPages = dynamic(
  () => import("@/features/ai/pages").then((module) => module.AiPages),
  { loading: () => <Loading variant="page" /> },
);
const RegistryPages = dynamic(
  () =>
    import("@/features/registry/pages").then((module) => module.RegistryPages),
  { loading: () => <Loading variant="page" /> },
);
const GroupRegistryPages = dynamic(
  () =>
    import("@/features/registry/pages").then(
      (module) => module.GroupRegistryPages,
    ),
  { loading: () => <Loading variant="page" /> },
);
const WebhookPages = dynamic(
  () =>
    import("@/features/webhooks/pages").then((module) => module.WebhookPages),
  { loading: () => <Loading variant="page" /> },
);
const MergeRequestSettings = dynamic(
  () =>
    import("@/features/merge_requests/settings").then(
      (module) => module.MergeRequestSettings,
    ),
  { loading: () => <Loading variant="page" /> },
);
const RepositorySettings = dynamic(
  () =>
    import("@/features/repository/settings").then(
      (module) => module.RepositorySettings,
    ),
  { loading: () => <Loading variant="page" /> },
);
const GroupGeneralSettings = dynamic(
  () =>
    import("./group_settings").then((module) => module.GroupGeneralSettings),
  { loading: () => <Loading variant="page" /> },
);
const UserProfile = dynamic(
  () =>
    import("@/features/people/profile").then((module) => module.UserProfile),
  { loading: () => <Loading variant="page" /> },
);
const ContentPages = dynamic(
  () =>
    import("@/features/content/pages").then((module) => module.ContentPages),
  { loading: () => <Loading variant="page" /> },
);
type Kind = "project" | "group";
const newRoute = { project: "/projects/new", group: "/groups/new" };
const initialization = projectSchema.extend({
  initialize_with_readme: z
    .literal("on")
    .optional()
    .transform((value) => value === "on"),
  gitignore: z
    .enum(["", "Rust", "Node", "Python"])
    .transform((value) => value || null),
  license: z
    .enum(["", "MIT", "Apache-2.0"])
    .transform((value) => value || null),
});
const groupSchema = projectSchema.pick({ name: true, path: true }).extend({
  parent_id: z.union([z.literal("").transform(() => null), id]),
});
const membership = z.object({
  user_id: z
    .string()
    .min(1, "Select a user to add.")
    .pipe(z.coerce.number<string>().int().positive()),
  access_level: z.coerce.number().pipe(z.literal([10, 20, 30, 40, 50])),
});
const TABS = [
  { key: "all", label: "All", query: {} },
  {
    key: "personal",
    label: "Personal",
    query: { personal: true, archived: false },
  },
  {
    key: "member",
    label: "Member",
    query: { membership: true, archived: false },
  },
  {
    key: "inactive",
    label: "Inactive",
    query: { membership: true, archived: true },
  },
] as const;
const EMPTY = {
  all: "Create a project of your own or in a group, or ask a team member to grant access.",
  personal: "Projects in your own namespace appear here.",
  member: "Projects you are a member of appear here.",
  inactive: "Archived projects appear here.",
};

/** The tabs and the filter above the project list (GitLab: Your work > Projects). */
function ProjectTabs({ current }: { current: string }) {
  const format = useFormat();
  const counts = useQuery({
    queryKey: ["project", "list", "counts"],
    queryFn: () => read(api.GET("/api/v1/projects/counts")),
  });
  return (
    <nav
      aria-label="Project lists"
      className="flex min-w-0 gap-1 overflow-x-auto border-b border-line"
    >
      {TABS.map((tab) => (
        <Link
          key={tab.key}
          href={tab.key === "all" ? "/" : "/?tab=" + tab.key}
          aria-current={tab.key === current ? "page" : undefined}
          className={cn(
            "flex shrink-0 items-center gap-2 border-b-2 px-3 py-2.5 font-medium",
            tab.key === current
              ? "border-accent"
              : "border-transparent text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
          )}
        >
          {tab.label}
          <span className="min-w-6 rounded-full bg-zinc-200/70 px-1.5 text-center text-xs leading-5 text-zinc-700 tabular-nums dark:bg-zinc-800 dark:text-zinc-300">
            {counts.data ? format.number(counts.data[tab.key]) : "–"}
          </span>
        </Link>
      ))}
    </nav>
  );
}

export function Dashboard({ kind, tab }: { kind: Kind; tab?: string }) {
  const isGroup = kind === "group";
  const current = TABS.find((item) => item.key === tab) ?? TABS[0];
  usePageTitle(
    isGroup
      ? "Explore groups"
      : current.key === "all"
        ? "Projects"
        : current.label + " projects",
  );
  const own = ownNamespace(useAccount().data);
  const searchId = useId();
  const [text, setText] = useState("");
  const search = useDebounced(isGroup ? "" : text.trim());
  const data = usePages<Resource>(
    isGroup ? [kind, "list"] : [kind, "list", current.key, search],
    (query) =>
      isGroup
        ? api.GET("/api/v1/groups", { params: { query } })
        : api.GET("/api/v1/projects", {
            params: {
              query: {
                ...query,
                ...current.query,
                search: search || undefined,
              },
            },
          }),
    { scope: isGroup ? 2 : 3 },
  );
  useLiveProjects(data);
  const personal = !isGroup && current.key === "personal";
  const createHref =
    personal && own
      ? newRoute.project + "?namespace=" + String(own.id)
      : newRoute[kind];
  return (
    <Section
      title={isGroup ? "Groups" : "Projects"}
      description={
        isGroup
          ? "Organize projects and share access across a team."
          : "Projects you can access on this instance."
      }
      actions={
        <div className="flex flex-wrap gap-2">
          <Button asChild variant="outline">
            <Link href={isGroup ? "/groups/restore" : "/projects/restore"}>
              Restore {kind}
            </Link>
          </Button>
          <Button asChild>
            <Link href={createHref}>
              <Plus />
              New {kind}
            </Link>
          </Button>
        </div>
      }
    >
      {!isGroup && (
        <div className="grid min-w-0 gap-4">
          <ProjectTabs current={current.key} />
          <div>
            <label htmlFor={searchId} className="sr-only">
              Filter projects by name
            </label>
            <Input
              id={searchId}
              type="search"
              value={text}
              maxLength={255}
              placeholder="Filter by name"
              autoComplete="off"
              className="sm:max-w-md"
              onChange={(event) => {
                setText(event.target.value);
              }}
            />
          </div>
        </div>
      )}
      {data.isPending ? (
        <Loading variant="page" />
      ) : data.isError ? (
        <Retry error={data.error} refetch={data.refetch} />
      ) : data.items.length ? (
        <div
          className="grid min-w-0 justify-items-start gap-4 *:first:w-full"
          aria-busy={data.isPlaceholderData}
        >
          <ResourceList items={data.items} />
          <LoadMore list={data} />
        </div>
      ) : search ? (
        <Panel className="grid justify-items-center gap-3 py-14 text-center">
          <SearchX aria-hidden className="text-muted" size={32} />
          <h2 className="text-lg font-semibold">No results found</h2>
          <p className="text-muted">Edit your filter and try again.</p>
        </Panel>
      ) : (
        <Panel className="grid justify-items-center gap-3 py-14 text-center sm:py-16">
          <FolderPlus className="text-accent" size={36} />
          <h2 className="text-lg font-semibold">
            {personal
              ? "No personal projects yet"
              : !isGroup && current.key === "inactive"
                ? "No inactive projects"
                : "No " + kind + "s yet"}
          </h2>
          <p className="max-w-sm text-muted">
            {isGroup
              ? "Create a group to bring your team and projects together."
              : EMPTY[current.key]}
          </p>
          {(isGroup || current.key !== "inactive") && (
            <Button asChild variant="outline">
              <Link href={createHref}>Create a {kind}</Link>
            </Button>
          )}
        </Panel>
      )}
    </Section>
  );
}

export function Create({ kind, parent }: { kind: Kind; parent?: string }) {
  usePageTitle("New " + kind);
  const user = useAccount();
  const list = usePages<Models["Group"]>(["group", "list"], (query) =>
    api.GET("/api/v1/groups", { params: { query } }),
  );
  const isGroup = kind === "group";
  const available = list.items.filter(
    (group) =>
      group.access_level >= 40 &&
      (!isGroup || group.full_path.split("/").length < 10),
  );
  const own = isGroup ? undefined : ownNamespace(user.data);
  const title = isGroup ? "Group" : "Project";
  return (
    <Section
      title={"New " + kind}
      description={
        isGroup
          ? "A subgroup inherits access from its parent group."
          : "Choose where this project belongs and who can see it."
      }
    >
      {list.isPending || (!isGroup && user.isPending) ? (
        <Loading variant="page" />
      ) : list.isError ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : !isGroup && !own && !available.length ? (
        <Panel className="grid max-w-xl justify-items-start gap-4">
          <LoadMore list={list} />
          <p>Create a group before starting your first project.</p>
          <Button asChild>
            <Link href="/groups/new">New group</Link>
          </Button>
        </Panel>
      ) : (
        <Panel className="max-w-xl">
          <Form
            submit={"Create " + kind}
            onSave={async (fields) => {
              const created = isGroup
                ? await read(
                    api.POST("/api/v1/groups", {
                      body: groupSchema.parse(fields),
                    }),
                  )
                : await read(
                    api.POST("/api/v1/projects", {
                      body: initialization.parse(fields),
                    }),
                  );
              location.assign("/" + created.full_path);
            }}
          >
            <Field label={title + " name"}>
              <Input name="name" autoComplete="off" required maxLength={128} />
            </Field>
            <Field label={isGroup ? "Parent group" : "Project namespace"}>
              {isGroup ? (
                <Select name="parent_id" defaultValue={parent ?? ""}>
                  <option value="">No parent group</option>
                  {available.map((group) => (
                    <option key={group.id} value={group.id}>
                      {group.full_path}
                    </option>
                  ))}
                </Select>
              ) : (
                <NamespaceSelect
                  own={own}
                  groups={available}
                  defaultValue={parent}
                />
              )}
            </Field>
            <LoadMore list={list} />
            <Field
              label={title + " path"}
              hint="Use lowercase letters, numbers, hyphens and underscores."
            >
              <Input
                name="path"
                autoComplete="off"
                required
                spellCheck={false}
                className="font-mono"
                maxLength={63}
              />
            </Field>
            {!isGroup && (
              <Field
                label="Visibility"
                hint="Private projects are visible to members only. Everyone signed in can view internal projects."
              >
                <Select
                  name="visibility"
                  defaultValue={
                    user.data?.default_visibility === "internal"
                      ? "internal"
                      : "private"
                  }
                >
                  <option value="private">Private</option>
                  <option value="internal">Internal</option>
                </Select>
              </Field>
            )}
            {!isGroup && (
              <fieldset className="grid gap-4 border-t border-line pt-4">
                <h2 className="font-semibold">Initialize repository</h2>
                <p className="text-sm text-muted">
                  Leave all options blank to start with an empty repository.
                </p>
                <label className="flex items-center gap-2">
                  <input type="checkbox" name="initialize_with_readme" />
                  Initialize repository with a README
                </label>
                <Field label=".gitignore template">
                  <Select name="gitignore">
                    <option value="">None</option>
                    {["Rust", "Node", "Python"].map((label) => (
                      <option key={label}>{label}</option>
                    ))}
                  </Select>
                </Field>
                <Field label="License">
                  <Select name="license">
                    <option value="">None</option>
                    <option>MIT</option>
                    <option>Apache-2.0</option>
                  </Select>
                </Field>
              </fieldset>
            )}
          </Form>
        </Panel>
      )}
    </Section>
  );
}

/**
 * The project or group at `path`. An old path of a renamed or moved one
 * answers 308 to its current API URL (API.md); only this lookup follows that
 * redirect, and only within this origin's API, so the page can then replace
 * the old URL with the canonical one.
 */
async function resolve(path: string): Promise<Resource> {
  const params = { path: { id: path } };
  const follow = { params, redirect: "follow" as const };
  const sameApi = (response: Response) => {
    if (!response.redirected) return;
    const url = new URL(response.url);
    if (
      url.origin !== window.location.origin ||
      !url.pathname.startsWith("/api/v1/")
    )
      throw new ApiFailure(502);
  };
  if (path.includes("/")) {
    const project = await api.GET("/api/v1/projects/{id}", follow);
    sameApi(project.response);
    if (project.data) return project.data;
    if (project.response.status !== 404)
      throw new ApiFailure(project.response.status);
  }
  const group = await api.GET("/api/v1/groups/{id}", follow);
  sameApi(group.response);
  return read(Promise.resolve(group));
}

/** Sets the tab title from a branch that cannot call the hook itself. */
function Title({ parts }: { parts: string[] }) {
  usePageTitle(...parts);
  return null;
}

function Members({ item }: { item: Resource }) {
  const isGroup = !("visibility" in item);
  const params = { path: { id: String(item.id) } };
  const endpoint = isGroup
    ? "/api/v1/groups/{id}/members"
    : "/api/v1/projects/{id}/members";
  const list = usePages<Models["Member"]>(
    ["members", endpoint, item.id],
    (query) => api.GET(endpoint, { params: { ...params, query } }),
  );
  const inheritedEndpoint = isGroup
    ? "/api/v1/groups/{id}/members/inherited"
    : "/api/v1/projects/{id}/members/inherited";
  const inherited = usePages<Models["InheritedMember"]>(
    ["members", inheritedEndpoint, item.id],
    (query) => api.GET(inheritedEndpoint, { params: { ...params, query } }),
  );
  const user = useAccount();
  const [edit, setEdit] = useState<{ id: number; remove: boolean }>();
  const [added, setAdded] = useState<Models["Member"]>();
  const [chosen, setChosen] = useState<PickerUser[]>([]);
  const client = useQueryClient();
  const refresh = async () => {
    await Promise.all(
      pickerInvalidations().map((filter) => client.invalidateQueries(filter)),
    );
    await Promise.all([list.refetch(), inherited.refetch()]);
  };
  if (list.isPending) return <Loading variant="page" />;
  if (list.isError) return <Retry error={list.error} refetch={list.refetch} />;
  const canAdd =
    item.access_level === 50 && !("archived" in item && item.archived);
  const change = isGroup
    ? "/api/v1/groups/{id}/members/{user_id}"
    : "/api/v1/projects/{id}/members/{user_id}";
  const ownerCount = list.items.filter(
    (member) => member.access_level === 50,
  ).length;
  // The person whose namespace holds the project always owns it.
  const [namespace, ...nested] = item.full_path.split("/");
  const personalOwner = isGroup || nested.length !== 1 ? undefined : namespace;
  function canChange(member: Models["Member"]) {
    return (
      canAdd &&
      member.username.toLowerCase() !== personalOwner &&
      user.data &&
      member.user_id !== user.data.id &&
      (member.access_level !== 50 || ownerCount > 1)
    );
  }
  return (
    <div className="grid gap-5">
      {canAdd && (
        <Panel>
          <Form
            submit="Add member"
            className="items-start sm:grid-cols-2 [&>button]:justify-self-start"
            onSave={async (fields) => {
              const body = membership
                .refine(
                  (value) => value.user_id !== user.data?.id,
                  "You cannot edit your own membership.",
                )
                .parse(fields);
              const member = await read(api.POST(endpoint, { params, body }));
              setAdded(member);
              setChosen([]);
              await refresh();
            }}
          >
            <Field
              label="User"
              hint="Users who are already direct members are not listed."
            >
              <UserPicker
                label="User"
                name="user_id"
                source={
                  isGroup
                    ? { kind: "instance", excludeGroup: item.id }
                    : { kind: "instance", excludeProject: item.id }
                }
                value={chosen}
                onChange={setChosen}
              />
            </Field>
            <Field label="Access level">
              <Select name="access_level" defaultValue="10">
                {Array.from(roles, ([value, label]) => (
                  <option key={value} value={value}>
                    {label}
                  </option>
                ))}
              </Select>
            </Field>
          </Form>
        </Panel>
      )}
      {added && !list.items.some((m) => m.user_id === added.user_id) && (
        <p role="status">@{added.username} added</p>
      )}
      <Panel className="p-0 sm:p-0">
        <h2 className="border-b border-line p-4 font-semibold">Members</h2>
        {list.items.length ? (
          <ul className="divide-y divide-line" aria-label="Members">
            {list.items.map((member) => (
              <li
                className="flex flex-wrap items-center gap-3 p-4"
                key={member.user_id}
              >
                <span className="mr-auto flex min-w-0 items-center gap-3">
                  <UserAvatar
                    user={{ ...member, id: member.user_id }}
                    size={32}
                  />
                  <span className="grid min-w-0">
                    <Link
                      href={profileHref(member.username)}
                      className="font-medium wrap-anywhere hover:underline"
                    >
                      {member.name}
                    </Link>
                    <span className="text-xs text-muted wrap-anywhere">
                      @{member.username}
                    </span>
                  </span>
                </span>
                <span className="rounded-full border border-line px-3 py-1 text-xs">
                  {roles.get(member.access_level)}
                </span>
                {canChange(member) && (
                  <div className="flex flex-wrap gap-2">
                    <Button
                      variant="outline"
                      aria-label={"Edit role for @" + member.username}
                      onClick={() => {
                        setEdit({ id: member.user_id, remove: false });
                      }}
                    >
                      Edit role
                    </Button>
                    <Button
                      variant="ghost"
                      aria-label={"Remove @" + member.username}
                      onClick={() => {
                        setEdit({ id: member.user_id, remove: true });
                      }}
                    >
                      Remove
                    </Button>
                  </div>
                )}
                {canChange(member) && edit && edit.id === member.user_id && (
                  <div className="w-full rounded-lg border border-line p-4">
                    <Form
                      key={String(edit.remove)}
                      className="items-end sm:grid-cols-[1fr_auto_auto]"
                      submit={edit.remove ? "Confirm removal" : "Save role"}
                      onSave={async (fields) => {
                        const params = {
                          path: { id: item.id, user_id: member.user_id },
                        };
                        if (edit.remove)
                          await complete(api.DELETE(change, { params }));
                        else
                          await read(
                            api.PATCH(change, {
                              params,
                              body: membership
                                .pick({ access_level: true })
                                .parse(fields),
                            }),
                          );
                        setAdded(undefined);
                        setEdit(undefined);
                        await refresh();
                      }}
                    >
                      {edit.remove ? (
                        <p>
                          Remove @{member.username} from {item.name}? Any
                          inherited access remains.
                        </p>
                      ) : (
                        <Field label={"Role for @" + member.username}>
                          <Select
                            name="access_level"
                            defaultValue={member.access_level}
                          >
                            {Array.from(roles, ([value, label]) => (
                              <option key={value} value={value}>
                                {label}
                              </option>
                            ))}
                          </Select>
                        </Field>
                      )}
                      <Button
                        type="button"
                        variant="ghost"
                        onClick={() => {
                          setEdit(undefined);
                        }}
                      >
                        Cancel
                      </Button>
                    </Form>
                  </div>
                )}
              </li>
            ))}
          </ul>
        ) : (
          <p className="p-4 text-muted">No direct members.</p>
        )}
      </Panel>
      <LoadMore list={list} />
      {inherited.isError ? (
        <Retry
          heading="Inherited members"
          error={inherited.error}
          refetch={inherited.refetch}
        />
      ) : (
        inherited.items.length > 0 && (
          <Panel className="p-0 sm:p-0">
            <div className="grid gap-1 border-b border-line p-4">
              <h2 className="font-semibold">Inherited members</h2>
              <p className="text-sm text-muted">
                They have access through a parent group. Change their role
                there.
              </p>
            </div>
            <ul className="divide-y divide-line" aria-label="Inherited members">
              {inherited.items.map((member) => (
                <li
                  className="flex flex-wrap items-center gap-3 p-4"
                  key={member.user_id}
                >
                  <span className="mr-auto flex min-w-0 items-center gap-3">
                    <UserAvatar
                      user={{ ...member, id: member.user_id }}
                      size={32}
                    />
                    <span className="grid min-w-0">
                      <Link
                        href={profileHref(member.username)}
                        className="font-medium wrap-anywhere hover:underline"
                      >
                        {member.name}
                      </Link>
                      <span className="text-xs text-muted wrap-anywhere">
                        @{member.username} · Inherited from{" "}
                        <Link
                          href={
                            "/" +
                            member.source.full_path +
                            "/-/settings/members"
                          }
                          className="text-accent hover:underline"
                        >
                          {member.source.full_path}
                        </Link>
                      </span>
                    </span>
                  </span>
                  <span className="rounded-full border border-line px-3 py-1 text-xs">
                    {roles.get(member.access_level)}
                  </span>
                </li>
              ))}
            </ul>
          </Panel>
        )
      )}
      <LoadMore list={inherited} />
    </div>
  );
}

export function Overview({
  path,
  members,
  settings = false,
  route = [],
}: {
  path: string;
  members: boolean;
  settings?: boolean;
  route?: string[];
}) {
  const result = useQuery({
    queryKey: ["resource", path],
    queryFn: () => resolve(path),
  });
  const canonical = result.data?.full_path;
  const suffix = route.length
    ? "/-/" + route.map(encodeURIComponent).join("/")
    : "";
  useEffect(() => {
    if (canonical && canonical !== path)
      location.replace("/" + canonical + suffix);
  }, [canonical, path, suffix]);
  if (result.isPending) return <Loading variant="page" />;
  // One segment that is no group is a person's namespace: their profile. It
  // tells a missing account from an existing one itself.
  if (
    result.isError &&
    result.error instanceof ApiFailure &&
    result.error.status === 404 &&
    !path.includes("/") &&
    !route.length
  )
    return <UserProfile username={path} />;
  if (result.isError)
    // A project or group the user may not see reads like a missing one.
    return result.error instanceof ApiFailure && result.error.status === 404 ? (
      <NotFound what="project or group" />
    ) : (
      <Retry
        heading="Project or group"
        error={result.error}
        refetch={result.refetch}
      />
    );
  const item = result.data;
  if (mergeRequestRoute(route) && "visibility" in item)
    return <MergeRequests project={item} route={route} />;
  if (mergeRequestRoute(route) && route.length === 1 && !("visibility" in item))
    return (
      <Suspense fallback={<Loading variant="page" />}>
        <GroupMergeRequestList group={item} />
      </Suspense>
    );
  if (contentRoute(route, !("visibility" in item)))
    return <ContentPages item={item} route={route} />;
  if (ciRoute(route, !("visibility" in item)))
    return "visibility" in item ? (
      <CiPages project={item} route={route} />
    ) : (
      <GroupCiPages group={item} />
    );
  if (aiRoute(route) && "visibility" in item)
    return <AiPages project={item} route={route} />;
  if (registryRoute(route, !("visibility" in item)))
    return "visibility" in item ? (
      <RegistryPages project={item} route={route} />
    ) : (
      <GroupRegistryPages group={item} />
    );
  if (webhooksRoute(route)) return <WebhookPages item={item} route={route} />;
  if (planningRoute(route, !("visibility" in item)))
    return <Planning item={item} route={route} />;
  const tokens = route[0] === "settings" && route[1] === "access_tokens";
  const mergeSettings =
    route[0] === "settings" && route[1] === "merge_requests";
  if (settings && !("visibility" in item))
    return <GroupGeneralSettings key={item.id} group={item} />;
  if (route.length && !members && !("visibility" in item))
    return <NotFound what="page" />;
  if (settings && "visibility" in item) return <Settings project={item} />;
  if (
    route[0] === "settings" &&
    route[1] === "repository" &&
    "visibility" in item
  )
    return <RepositorySettings key={item.id} project={item} />;
  if (mergeSettings && "visibility" in item)
    return (
      <SettingsPage
        path={item.full_path}
        page="Merge requests"
        title="Merge request settings"
      >
        <MergeRequestSettings key={item.id} project={item} />
      </SettingsPage>
    );
  if (tokens)
    return "visibility" in item ? (
      <ProjectTokens key={item.id} project={item} />
    ) : (
      <NotFound what="page" />
    );
  const full = "/" + item.full_path;
  const segments = item.full_path.split("/");
  const home = "visibility" in item && !members && !route.length;
  return (
    <div className="grid min-w-0 gap-5">
      {(members || !("visibility" in item)) && (
        <Title parts={[members ? "Members" : "", titlePath(item.full_path)]} />
      )}
      <nav aria-label="Breadcrumb">
        <ol className="flex flex-wrap items-center gap-2 text-xs text-muted">
          <li>
            <Link
              className="hover:underline"
              href={"visibility" in item ? "/" : "/explore"}
            >
              {"visibility" in item ? "Projects" : "Groups"}
            </Link>
          </li>
          {segments.map((name, index) => {
            const href = "/" + segments.slice(0, index + 1).join("/");
            return (
              <li key={href} className="flex min-w-0 items-center gap-2">
                <ChevronRight aria-hidden size={12} />
                <Link
                  href={href}
                  aria-current={
                    href === full && !route.length && !members
                      ? "page"
                      : undefined
                  }
                  className="wrap-anywhere hover:underline"
                >
                  {name}
                </Link>
              </li>
            );
          })}
          {members && (
            <li className="flex gap-2" aria-current="page">
              <ChevronRight aria-hidden size={12} />
              Members
            </li>
          )}
        </ol>
      </nav>
      {home ? (
        <Repository project={item} route={route} />
      ) : (
        <Section
          title={item.name}
          icon={
            <EntityAvatar
              entity={item}
              kind={"visibility" in item ? "project" : "group"}
              size={48}
            />
          }
          description={
            "archived" in item && item.archived
              ? "Archived · This project is read-only."
              : members
                ? item.access_level === 50
                  ? "Manage who has access, directly or through a group."
                  : "Who has access, directly or through a group."
                : undefined
          }
          actions={
            <div className="flex flex-wrap gap-2">
              {item.access_level >= ("visibility" in item ? 40 : 50) && (
                <Button variant="outline" asChild>
                  <Link href={full + "/-/settings/general"}>Settings</Link>
                </Button>
              )}
              <Button variant="outline" asChild>
                <Link href={members ? full : full + "/-/settings/members"}>
                  <Users />
                  {members ? "Overview" : "Members"}
                </Link>
              </Button>
            </div>
          }
        >
          {members ? (
            <Members item={item} />
          ) : "visibility" in item ? (
            <Repository project={item} route={route} />
          ) : (
            <>
              <Panel className="grid gap-4">
                <h2 className="font-semibold">Group overview</h2>
                {item.description && <p>{item.description}</p>}
                <p className="text-muted">
                  {item.limited
                    ? "You are not a member of this group. You can see it because you are a member of a project or subgroup in it, so only those are listed."
                    : "Your access level · " +
                      (roles.get(item.access_level) ?? "None")}
                </p>
                {item.access_level >= 40 && (
                  <div className="flex flex-wrap gap-2">
                    <Button asChild>
                      <Link
                        href={
                          "/projects/new?namespace=" + String(item.namespace_id)
                        }
                      >
                        <Plus />
                        New project
                      </Link>
                    </Button>
                    {item.full_path.split("/").length < 10 && (
                      <Button asChild variant="outline">
                        <Link href={"/groups/new?parent=" + String(item.id)}>
                          New subgroup
                        </Link>
                      </Button>
                    )}
                  </div>
                )}
              </Panel>
              <GroupChildren group={item} />
            </>
          )}
        </Section>
      )}
    </div>
  );
}
