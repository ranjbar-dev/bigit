"use client";
import { NotFound } from "@/features/issues/components";
import { z } from "zod";
import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { api, read, complete, type Models } from "@/lib/api/client";
import { Input, Select } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { Field, Form, Panel, Section, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import { usePages, LoadMore } from "@/features/shared/pages";
import { navigate } from "@/features/shared/navigate";
import { SettingsBlock, SettingsPage } from "@/features/shared/settings";
import { usePageTitle } from "@/features/shared/title";
import { CopyField } from "@/features/content/ui";
import { useAccount } from "@/features/auth/account";
import { NamespaceSelect, ownNamespace } from "./namespace_select";
import { conflict, id, projectSchema, slug } from "./validation";
import { ProjectFeatures } from "./features";
import { AvatarSetting } from "./avatar_setting";

type Project = Models["Project"];

const MAINTAINER = 40;
const OWNER = 50;

export function Restore({ projectId }: { projectId?: string }) {
  usePageTitle("Restore project");
  return (
    <Section
      title="Restore project"
      description="Owners can restore a deleted project within seven days of deletion."
    >
      <Panel className="max-w-xl">
        {projectId && (
          <p className="mb-5" role="status">
            Save this link or the ID #{projectId} to restore the project later.
          </p>
        )}
        <Form
          submit="Restore project"
          onSave={async (fields) => {
            const project = await read(
              api.POST("/api/v1/projects/{id}/restore", {
                params: { path: { id: id.parse(fields.id) } },
              }),
            );
            navigate("/" + project.full_path, { replace: true });
          }}
        >
          <Field label="Project ID">
            <Input
              name="id"
              type="number"
              required
              min={1}
              step={1}
              defaultValue={projectId}
            />
          </Field>
        </Form>
      </Panel>
    </Section>
  );
}

/** The project in the shell's cache (sidebar, header) and on this page. */
function useProjectCache() {
  const client = useQueryClient();
  return (project: Project) => {
    client.setQueryData(["resource", project.full_path], project);
  };
}

function ConfirmPath({ project }: { project: Project }) {
  return (
    <Field
      label="Confirm project path"
      hint={"Type " + project.full_path + " to confirm."}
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
function verify(project: Project, input: unknown) {
  z.string()
    .refine(
      (value) => value === project.full_path,
      "Enter the full project path exactly as shown.",
    )
    .parse(input);
}

const changed = conflict(
  "The project could not be changed: the path may be taken, or the project changed in the meantime. Reload and try again.",
);

/** The project avatar (Maintainer and above, as in GitLab). */
function ProjectAvatar({ project }: { project: Project }) {
  const cache = useProjectCache();
  const client = useQueryClient();
  const changed = (updated: Project) => {
    cache(updated);
    // The project lists and group overviews show the avatar too.
    void client.invalidateQueries({ queryKey: ["project", "list"] });
    void client.invalidateQueries({ queryKey: ["group"] });
  };
  const params = { path: { id: project.id } };
  return (
    <AvatarSetting
      kind="project"
      entity={project}
      onSave={async (body) => {
        changed(
          await read(api.PUT("/api/v1/projects/{id}/avatar", { params, body })),
        );
      }}
      onRemove={async () => {
        changed(
          await read(api.DELETE("/api/v1/projects/{id}/avatar", { params })),
        );
      }}
    />
  );
}

function Naming({
  project,
  editable,
}: {
  project: Project;
  editable: boolean;
}) {
  const cache = useProjectCache();
  const description = project.description?.trim();
  const details = (
    <>
      <CopyField label="Project ID" value={String(project.id)} />
      {description && (
        <div className="grid gap-1.5">
          <h3 className="text-sm font-medium">Project description</h3>
          <p className="text-sm whitespace-pre-wrap wrap-anywhere">
            {description}
          </p>
        </div>
      )}
    </>
  );
  if (!editable)
    return (
      <div className="grid max-w-2xl gap-5">
        <div className="grid gap-1.5">
          <h3 className="text-sm font-medium">Project name</h3>
          <p className="wrap-anywhere">{project.name}</p>
        </div>
        {details}
      </div>
    );
  return (
    <Form
      label="Naming"
      submit="Save changes"
      className="max-w-2xl"
      describe={changed}
      onSave={async (fields) => {
        const { name } = projectSchema.pick({ name: true }).parse(fields);
        if (name === project.name) {
          toast.success("No changes to save.");
          return;
        }
        const updated = await read(
          api.PATCH("/api/v1/projects/{id}", {
            params: { path: { id: project.id } },
            body: { name },
          }),
        );
        cache(updated);
        toast.success("Project '" + updated.name + "' was updated.");
      }}
    >
      <Field label="Project name">
        <Input
          name="name"
          required
          maxLength={128}
          autoComplete="off"
          defaultValue={project.name}
        />
      </Field>
      {details}
    </Form>
  );
}

function Visibility({ project }: { project: Project }) {
  const cache = useProjectCache();
  return (
    <Form
      label="Visibility"
      submit="Save changes"
      className="max-w-2xl"
      describe={changed}
      onSave={async (fields) => {
        const { visibility } = projectSchema
          .pick({ visibility: true })
          .parse(fields);
        if (visibility === project.visibility) {
          toast.success("No changes to save.");
          return;
        }
        const updated = await read(
          api.PATCH("/api/v1/projects/{id}", {
            params: { path: { id: project.id } },
            body: { visibility },
          }),
        );
        cache(updated);
        toast.success("Project '" + updated.name + "' was updated.");
      }}
    >
      <Field
        label="Project visibility"
        hint="Private projects are visible to members only. Everyone signed in can view internal projects."
      >
        <Select name="visibility" defaultValue={project.visibility}>
          <option value="private">Private</option>
          <option value="internal">Internal</option>
        </Select>
      </Field>
    </Form>
  );
}

function ChangePath({ project }: { project: Project }) {
  const segments = project.full_path.split("/");
  const current = segments.at(-1) ?? "";
  const prefix = segments.slice(0, -1).join("/") + "/";
  const [pending, setPending] = useState<string>();
  const cache = useProjectCache();
  return (
    <div className="grid max-w-2xl gap-4">
      <h3 className="font-semibold">Change path</h3>
      <p
        role="note"
        className="rounded-lg border border-amber-500/40 bg-amber-500/5 p-3 text-sm"
      >
        Changing the path changes the project URL and the URLs of its
        repository. The old URLs redirect to the new ones, but update your local
        repositories&rsquo; remotes and any links you keep elsewhere.
      </p>
      {pending === undefined ? (
        <Form
          label="Change path"
          submit="Change path"
          onSave={(fields) => {
            const path = slug.safeParse(fields.path);
            if (!path.success) return Promise.reject(path.error);
            if (path.data === current) toast.success("No changes to save.");
            else setPending(path.data);
            return Promise.resolve();
          }}
        >
          <Field
            label="Path"
            hint={
              "/" +
              prefix +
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
      ) : (
        <Form
          label="Confirm path change"
          submit="Confirm path change"
          describe={changed}
          onSave={async () => {
            const updated = await read(
              api.PATCH("/api/v1/projects/{id}", {
                params: { path: { id: project.id } },
                body: { path: pending },
              }),
            );
            cache(updated);
            toast.success("Project path changed.");
            navigate("/" + updated.full_path + "/-/settings/general");
          }}
        >
          <p className="wrap-anywhere">
            Move the project from <code>{project.full_path}</code> to{" "}
            <code>{prefix + pending}</code>?
          </p>
          <Button
            type="button"
            variant="ghost"
            onClick={() => {
              setPending(undefined);
            }}
          >
            Cancel
          </Button>
        </Form>
      )}
    </div>
  );
}

function Transfer({ project }: { project: Project }) {
  const personal = ownNamespace(useAccount().data);
  const groups = usePages<Models["Group"]>(["group", "list"], (query) =>
    api.GET("/api/v1/groups", { params: { query } }),
  );
  if (groups.error)
    return <Retry error={groups.error} refetch={groups.refetch} />;
  if (groups.isPending) return <Loading />;
  const options = groups.items.filter(
    (group) =>
      group.namespace_id !== project.namespace_id &&
      group.access_level === OWNER,
  );
  const own = personal?.id === project.namespace_id ? undefined : personal;
  return (
    <div className="grid max-w-2xl gap-4">
      <h3 className="font-semibold">Transfer project</h3>
      <p className="text-sm text-muted">
        Moving the project changes its URL and inherited access. Members of a
        destination group will inherit access; in your personal namespace only
        direct members keep theirs.
      </p>
      {own || options.length ? (
        <Form
          label="Transfer project"
          submit="Transfer project"
          describe={conflict(
            "The project can’t move there: the destination may already have a project with this path.",
          )}
          onSave={async (fields) => {
            const namespace_id = id.parse(fields.namespace_id);
            verify(project, fields.confirm);
            const moved = await read(
              api.POST("/api/v1/projects/{id}/transfer", {
                params: { path: { id: project.id } },
                body: { namespace_id },
              }),
            );
            navigate("/" + moved.full_path);
          }}
        >
          <Field label="Destination namespace">
            <NamespaceSelect own={own} groups={options} />
          </Field>
          <ConfirmPath project={project} />
        </Form>
      ) : (
        <p>No other eligible namespaces found.</p>
      )}
      <LoadMore list={groups} />
    </div>
  );
}

function Archive({ project }: { project: Project }) {
  const cache = useProjectCache();
  const params = { path: { id: project.id } };
  const archived = project.archived;
  return (
    <div className="grid max-w-2xl gap-4">
      <h3 className="font-semibold">
        {archived ? "Unarchive project" : "Archive project"}
      </h3>
      <p className="text-sm text-muted">
        {archived
          ? "Unarchive this project to allow pushes, comments and setting changes again."
          : "Archiving makes this project read-only until an owner unarchives it: nobody can push, comment or change settings."}
      </p>
      <Form
        label={archived ? "Unarchive project" : "Archive project"}
        submit={archived ? "Unarchive project" : "Archive project"}
        onSave={async () => {
          const updated = await read(
            api.POST(
              archived
                ? "/api/v1/projects/{id}/unarchive"
                : "/api/v1/projects/{id}/archive",
              { params },
            ),
          );
          cache(updated);
          toast.success(archived ? "Project unarchived." : "Project archived.");
        }}
      />
    </div>
  );
}

function Delete({ project }: { project: Project }) {
  return (
    <div className="grid max-w-2xl gap-4 rounded-xl border border-red-500/40 p-4">
      <h3 className="font-semibold text-red-700 dark:text-red-300">
        Delete project
      </h3>
      <p className="text-sm">
        This deletes project{" "}
        <strong className="wrap-anywhere">{project.name}</strong> (ID{" "}
        {project.id}) with its repository, issues, merge requests and pipelines.
        Owners can restore it within seven days; after that it is removed for
        good.
      </p>
      <Form
        label="Delete project"
        submit="Delete project"
        onSave={async (fields) => {
          verify(project, fields.confirm);
          await sudo(fields.password);
          await complete(
            api.DELETE("/api/v1/projects/{id}", {
              params: { path: { id: project.id } },
            }),
          );
          navigate("/projects/restore?id=" + String(project.id), {
            replace: true,
          });
        }}
      >
        <ConfirmPath project={project} />
        <CurrentPassword />
      </Form>
    </div>
  );
}

/**
 * `/<project>/-/settings/general` (GitLab: Settings > General). Maintainers
 * see the page; the name, visibility and Advanced need Owner, like the API.
 */
export function Settings({ project }: { project: Project }) {
  if (project.access_level < MAINTAINER) return <NotFound what="page" />;
  const owner = project.access_level >= OWNER;
  const archived = project.archived;
  return (
    <SettingsPage path={project.full_path} page="General">
      {archived && (
        <p role="note" className="rounded-lg border border-line p-3 text-sm">
          This project is archived and read-only. Unarchive it under Advanced to
          change its settings.
        </p>
      )}
      <SettingsBlock
        id="naming"
        title="Naming"
        description="Update your project name and avatar, and see its ID and description."
        open
      >
        <div className="grid gap-8">
          <Naming project={project} editable={owner && !archived} />
          {!archived && <ProjectAvatar project={project} />}
        </div>
      </SettingsBlock>
      {!archived && (
        <SettingsBlock
          id="permissions"
          title="Visibility, project features, permissions"
          description="Choose the visibility level and turn project features on or off."
        >
          <div className="grid gap-8">
            {owner && <Visibility project={project} />}
            <ProjectFeatures project={project} />
          </div>
        </SettingsBlock>
      )}
      {owner && (
        <SettingsBlock
          id="advanced"
          title="Advanced"
          description="Change the path, archive, transfer or delete this project."
        >
          <div className="grid gap-8">
            {!archived && <ChangePath project={project} />}
            <Archive project={project} />
            {!archived && <Transfer project={project} />}
            <Delete project={project} />
          </div>
        </SettingsBlock>
      )}
    </SettingsPage>
  );
}
