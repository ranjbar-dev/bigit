"use client";
import { NotFound } from "@/features/issues/components";
import { z } from "zod";
import { useState } from "react";
import { api, read, complete, type Models } from "@/lib/api/client";
import { Input, Select } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import {
  Field,
  Form,
  Panel,
  Section,
  Retry,
  Skeleton,
} from "@/features/shared/form";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import { usePages, LoadMore } from "@/features/shared/pages";
import { id, projectSchema } from "./validation";

type Project = Models["Project"];

function showProject(project: Project) {
  location.replace("/" + project.full_path);
}
export function Restore({ projectId }: { projectId?: string }) {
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
            showProject(project);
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
function Transfer({ project }: { project: Project }) {
  const groups = usePages<Models["Group"]>(["group", "list"], (query) =>
    api.GET("/api/v1/groups", { params: { query } }),
  );
  if (groups.error)
    return <Retry error={groups.error} refetch={groups.refetch} />;
  if (groups.isPending) return <Skeleton />;
  const options = groups.items.filter(
    (group) =>
      group.namespace_id !== project.namespace_id && group.access_level === 50,
  );
  return (
    <div className="grid gap-4">
      <p className="text-muted">
        Moving the project changes its URL and inherited access. Members of the
        destination group will inherit access.
      </p>
      {options.length ? (
        <Form
          submit="Confirm transfer"
          onSave={async (fields) => {
            const namespace_id = id.parse(fields.namespace_id);
            verify(project, fields.confirm);
            showProject(
              await read(
                api.POST("/api/v1/projects/{id}/transfer", {
                  params: { path: { id: project.id } },
                  body: { namespace_id },
                }),
              ),
            );
          }}
        >
          <Field label="Destination group">
            <Select name="namespace_id" defaultValue="" required>
              <option disabled value="">
                Choose a group
              </option>
              {options.map((group) => (
                <option key={group.id} value={group.namespace_id}>
                  {group.full_path}
                </option>
              ))}
            </Select>
          </Field>
          <ConfirmPath project={project} />
        </Form>
      ) : (
        <p>No other eligible groups found.</p>
      )}
      <LoadMore list={groups} />
    </div>
  );
}

export function Settings({ project }: { project: Project }) {
  const [action, setAction] = useState<"transfer" | "archive" | "delete">();
  const params = { path: { id: project.id } };
  if (project.access_level !== 50) return <NotFound what="page" />;
  if (project.archived)
    return (
      <Panel className="max-w-xl">
        <Form
          submit="Unarchive project"
          onSave={async () => {
            showProject(
              await read(
                api.POST("/api/v1/projects/{id}/unarchive", { params }),
              ),
            );
          }}
        >
          <h2 className="font-semibold">Archived project</h2>
          <p>Unarchive this project to allow changes again.</p>
        </Form>
      </Panel>
    );
  return (
    <>
      <Panel className="max-w-2xl">
        <Form
          submit="Save changes"
          onSave={async (fields) => {
            const value = projectSchema
              .omit({ namespace_id: true })
              .parse(fields);
            const body: Models["UpdateProject"] = {};
            if (value.name !== project.name) body.name = value.name;
            if (value.path !== project.full_path.split("/").at(-1))
              body.path = value.path;
            if (value.visibility !== project.visibility)
              body.visibility = value.visibility;
            if (!Object.keys(body).length) {
              showProject(project);
              return;
            }
            showProject(
              await read(api.PATCH("/api/v1/projects/{id}", { params, body })),
            );
          }}
        >
          <h2 className="text-lg font-semibold">General settings</h2>
          <Field label="Project name">
            <Input
              name="name"
              required
              maxLength={128}
              defaultValue={project.name}
            />
          </Field>
          <Field
            label="Project path"
            hint="Changing this path changes the project URL. Old paths redirect to the new location."
          >
            <Input
              name="path"
              className="font-mono"
              required
              maxLength={63}
              defaultValue={project.full_path.split("/").at(-1)}
            />
          </Field>
          <Field
            label="Visibility"
            hint="Everyone signed in can view internal projects."
          >
            <Select name="visibility" defaultValue={project.visibility}>
              <option value="private">Private</option>
              <option value="internal">Internal</option>
            </Select>
          </Field>
        </Form>
      </Panel>
      <Panel className="grid max-w-2xl gap-5">
        <h2 className="text-lg font-semibold">Advanced</h2>
        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            aria-expanded={action === "archive"}
            onClick={() => {
              setAction("archive");
            }}
          >
            Archive project
          </Button>
          <Button
            variant="outline"
            aria-expanded={action === "transfer"}
            onClick={() => {
              setAction("transfer");
            }}
          >
            Transfer project
          </Button>
          <Button
            className="text-red-700 dark:text-red-300"
            variant="outline"
            aria-expanded={action === "delete"}
            onClick={() => {
              setAction("delete");
            }}
          >
            Delete project
          </Button>
        </div>
        {action === "archive" && (
          <Form
            submit="Confirm archive"
            onSave={async () => {
              showProject(
                await read(
                  api.POST("/api/v1/projects/{id}/archive", { params }),
                ),
              );
            }}
          >
            <p>
              Archiving makes this project read-only until an owner unarchives
              it.
            </p>
          </Form>
        )}
        {action === "transfer" && <Transfer project={project} />}
        {action === "delete" && (
          <Form
            submit="Confirm deletion"
            onSave={async (fields) => {
              verify(project, fields.confirm);
              await sudo(fields.password);
              await complete(api.DELETE("/api/v1/projects/{id}", { params }));
              location.replace("/projects/restore?id=" + String(project.id));
            }}
          >
            <p>
              Project #{project.id} will become inaccessible. Owners can restore
              it for seven days.
            </p>
            <ConfirmPath project={project} />
            <CurrentPassword />
          </Form>
        )}
        {action && (
          <Button
            variant="ghost"
            onClick={() => {
              setAction(undefined);
            }}
          >
            Cancel
          </Button>
        )}
      </Panel>
    </>
  );
}
