"use client";
import { NotFound } from "@/features/issues/components";
import { useContext, useState } from "react";
import Link from "next/link";
import { useQueryClient } from "@tanstack/react-query";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import {
  Field,
  Form,
  Panel,
  ReadOnlySession,
  Retry,
  Skeleton,
} from "@/features/shared/form";
import { LoadMore } from "@/features/shared/pages";
import { api, read, complete, type Models } from "@/lib/api/client";
import { TagRelease } from "@/features/releases/tag";
import { useGitPages, useRefs } from "./pages";
import { link, type Project } from "./model";
import { RefField } from "./ref-selector";

export const refName = z
  .string()
  .min(1)
  .max(1024)
  .refine(
    (value) =>
      !value.startsWith("-") &&
      !value.endsWith(".") &&
      !value.includes("..") &&
      !value.includes("@{") &&
      value !== "@" &&
      !/[\s~^:?*[\\\p{Cc}]/u.test(value) &&
      value
        .split("/")
        .every(
          (part) => !!part && !part.startsWith(".") && !part.endsWith(".lock"),
        ),
    "Enter a valid Git ref name.",
  );
export function Refs({ project, tags }: { project: Project; tags: boolean }) {
  const readOnly = useContext(ReadOnlySession);
  const canEdit = !readOnly && !project.archived && project.access_level >= 30;
  const refs = useRefs(project, tags);
  const client = useQueryClient();
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState("");
  const [from, setFrom] = useState(project.default_branch);
  const label = tags ? "tag" : "branch";
  const id = String(project.id);
  async function refresh() {
    setAdding(false);
    setRemoving("");
    await client.invalidateQueries({
      predicate: ({ queryKey }) => queryKey[1] === project.id,
    });
  }
  return (
    <>
      <div className="flex items-center justify-between">
        <h2 className="text-lg font-semibold">{tags ? "Tags" : "Branches"}</h2>
        {canEdit && (
          <Button
            onClick={() => {
              setAdding(!adding);
              setRemoving("");
            }}
          >
            {adding ? "Cancel" : "New " + label}
          </Button>
        )}
      </div>
      {adding && (
        <Panel>
          <Form
            submit={"Create " + label}
            className="items-end sm:grid-cols-[1fr_1fr_auto]"
            onSave={async (fields) => {
              const body = z
                .object({ name: refName, ref_name: refName })
                .parse(fields);
              await read(
                api.POST(
                  tags
                    ? "/api/v1/projects/{id}/repository/tags"
                    : "/api/v1/projects/{id}/repository/branches",
                  { params: { path: { id } }, body },
                ),
              );
              await refresh();
            }}
          >
            <Field label={tags ? "Tag name" : "Branch name"}>
              <Input name="name" required />
            </Field>
            <RefField
              project={project}
              label="Create from"
              name="ref_name"
              commits
              value={from}
              onSelect={setFrom}
            />
          </Form>
        </Panel>
      )}
      {refs.error ? (
        <Retry error={refs.error} refetch={refs.refetch} />
      ) : refs.isPending ? (
        <Skeleton />
      ) : (
        <Panel className="grid divide-y divide-line py-0 sm:py-0">
          {!refs.items.length && (
            <p className="py-6 text-muted">
              No {tags ? "tags" : "branches"} yet. Push a commit before creating
              a {label}.
            </p>
          )}
          {refs.items.map((ref) => (
            <div key={ref.name} className="grid gap-3 py-4">
              <div className="flex flex-wrap items-center gap-3">
                <Link
                  className="font-mono font-semibold wrap-anywhere hover:underline"
                  href={link(project, "tree", ref.name)}
                >
                  {ref.name}
                </Link>
                {ref.default && (
                  <span className="rounded-full border border-line px-2 py-1 text-xs">
                    Default
                  </span>
                )}
                {ref.protected && (
                  <span className="rounded-full border border-line px-2 py-1 text-xs">
                    Protected
                  </span>
                )}
                <Link
                  className="ml-auto font-mono text-accent"
                  href={link(project, "commit", ref.target)}
                >
                  {ref.target.slice(0, 8)}
                </Link>
                <Link
                  className="text-accent"
                  href={link(project, "commits", ref.name)}
                >
                  History
                </Link>
                {canEdit && !tags && !ref.default && (
                  <Button asChild variant="outline">
                    <Link
                      aria-label={"Create merge request from " + ref.name}
                      href={
                        "/" +
                        project.full_path +
                        "/-/merge_requests/new?" +
                        new URLSearchParams({
                          "merge_request[source_branch]": ref.name,
                        }).toString()
                      }
                    >
                      Merge request
                    </Link>
                  </Button>
                )}
                {tags && <TagRelease project={project} tag={ref.name} />}
                {canEdit && !ref.default && (
                  <Button
                    variant="outline"
                    aria-label={"Delete " + label + " " + ref.name}
                    onClick={() => {
                      setRemoving(ref.name);
                      setAdding(false);
                    }}
                  >
                    Delete
                  </Button>
                )}
              </div>
              {removing === ref.name && (
                <Form
                  className="items-center sm:grid-cols-[1fr_auto_auto]"
                  submit={"Delete " + label}
                  onSave={async () => {
                    await complete(
                      api.DELETE(
                        tags
                          ? "/api/v1/projects/{id}/repository/tags/{name}"
                          : "/api/v1/projects/{id}/repository/branches/{name}",
                        { params: { path: { id, name: ref.name } } },
                      ),
                    );
                    await refresh();
                  }}
                >
                  <p className="wrap-anywhere">
                    Delete {label} <strong>{ref.name}</strong>?
                  </p>
                  <Button
                    type="button"
                    variant="ghost"
                    onClick={() => {
                      setRemoving("");
                    }}
                  >
                    Cancel
                  </Button>
                </Form>
              )}
            </div>
          ))}
        </Panel>
      )}
      <LoadMore list={refs} />
    </>
  );
}

const levels = new Map([
  [0, "No one"],
  [30, "Developers and above"],
  [40, "Maintainers and above"],
  [50, "Owners"],
]);
const level = z.coerce.number().pipe(z.literal([0, 30, 40, 50]));
const flag = z
  .literal("on")
  .optional()
  .transform((value) => value === "on");
export const ruleSchema = z.object({
  kind: z.enum(["branch", "tag"]),
  pattern: z.string().trim().min(1).max(255),
  push_access_level: level,
  merge_access_level: level,
  require_signed_commits: flag,
  allow_force_push: flag,
  allow_delete: flag,
  required_approvals: z.coerce.number().int().min(0).max(100),
  code_owner_approval: flag,
});
const flags = [
  ["require_signed_commits", "Require signed commits"],
  ["code_owner_approval", "Require Code Owner approval"],
  ["allow_force_push", "Allow force pushes"],
  ["allow_delete", "Allow deletion"],
] as const;
function Rule({
  rule,
  project,
  done,
}: {
  rule?: Models["ProtectedRef"];
  project: Project;
  done: () => Promise<void>;
}) {
  const id = String(project.id);
  return (
    <Form
      className="sm:grid-cols-2"
      submit={rule ? "Save rule" : "Protect ref"}
      onSave={async (fields) => {
        const body = ruleSchema.parse(fields);
        if (rule)
          await read(
            api.PATCH("/api/v1/projects/{id}/protected_refs/{pid}", {
              params: { path: { id, pid: rule.id } },
              body,
            }),
          );
        else
          await read(
            api.POST("/api/v1/projects/{id}/protected_refs", {
              params: { path: { id } },
              body,
            }),
          );
        await done();
      }}
    >
      <Field label="Ref type">
        <Select name="kind" defaultValue={rule?.kind ?? "branch"}>
          <option value="branch">Branch</option>
          <option value="tag">Tag</option>
        </Select>
      </Field>
      <Field label="Name or pattern">
        <Input
          name="pattern"
          required
          defaultValue={rule?.pattern}
          maxLength={255}
        />
      </Field>
      {(["push_access_level", "merge_access_level"] as const).map((key) => (
        <Field
          key={key}
          label={
            key === "push_access_level" ? "Allowed to push" : "Allowed to merge"
          }
        >
          <Select
            name={key}
            defaultValue={rule?.[key] ?? (key === "push_access_level" ? 0 : 40)}
          >
            {Array.from(levels, ([value, label]) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </Select>
        </Field>
      ))}
      <Field
        label="Required approvals"
        hint="Approvals or Code Owner review prevent direct pushes."
      >
        <Input
          name="required_approvals"
          type="number"
          min={0}
          max={100}
          required
          defaultValue={rule?.required_approvals ?? 0}
        />
      </Field>
      <div className="grid gap-2">
        {flags.map(([key, label]) => (
          <label className="flex items-center gap-2" key={key}>
            <input type="checkbox" name={key} defaultChecked={rule?.[key]} />
            {label}
          </label>
        ))}
      </div>
    </Form>
  );
}
export function Protection({ project }: { project: Project }) {
  const client = useQueryClient();
  const readOnly = useContext(ReadOnlySession);
  const canEdit = project.access_level >= 40 && !project.archived && !readOnly;
  const id = String(project.id);
  const list = useGitPages<Models["ProtectedRef"]>(
    ["rules", project.id],
    (query) =>
      api.GET("/api/v1/projects/{id}/protected_refs", {
        params: { path: { id }, query },
      }),
    project.access_level >= 40,
  );
  const [editing, setEditing] = useState<number | "new">();
  const [removing, setRemoving] = useState<number>();
  async function refresh() {
    setEditing(undefined);
    setRemoving(undefined);
    await Promise.all([
      list.refetch(),
      client.invalidateQueries({ queryKey: ["refs", project.id] }),
    ]);
  }
  if (project.access_level < 40) return <NotFound what="page" />;
  return (
    <>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-lg font-semibold">Protected branches and tags</h2>
        {canEdit && (
          <Button
            onClick={() => {
              setEditing("new");
              setRemoving(undefined);
            }}
          >
            Add rule
          </Button>
        )}
      </div>
      <p className="text-muted">A change must satisfy every matching rule.</p>
      {canEdit && editing !== undefined && (
        <Panel className="grid gap-3">
          <Rule
            key={editing}
            project={project}
            rule={list.items.find((rule) => rule.id === editing)}
            done={refresh}
          />
          <Button
            variant="ghost"
            onClick={() => {
              setEditing(undefined);
            }}
          >
            Cancel
          </Button>
        </Panel>
      )}
      {list.isPending ? (
        <Skeleton />
      ) : list.error ? (
        <Retry error={list.error} refetch={list.refetch} />
      ) : !list.items.length ? (
        <Panel>
          No protection rules. Add a rule to restrict changes to important
          branches and tags.
        </Panel>
      ) : (
        list.items.map((rule) => (
          <Panel className="grid gap-3" key={rule.id}>
            <div className="flex flex-wrap items-center gap-3">
              <strong className="mr-auto font-mono wrap-anywhere">
                {rule.pattern}
              </strong>
              <span className="capitalize">{rule.kind}</span>
              {canEdit && (
                <>
                  <Button
                    variant="outline"
                    onClick={() => {
                      setEditing(rule.id);
                      setRemoving(undefined);
                    }}
                  >
                    Edit rule
                  </Button>
                  <Button
                    variant="ghost"
                    onClick={() => {
                      setRemoving(rule.id);
                      setEditing(undefined);
                    }}
                  >
                    Unprotect
                  </Button>
                </>
              )}
            </div>
            <p>
              Push · {levels.get(rule.push_access_level)} / Merge ·{" "}
              {levels.get(rule.merge_access_level)}
            </p>
            <p className="text-sm text-muted">
              {[
                "Required approvals " + String(rule.required_approvals),
                ...flags.filter(([key]) => rule[key]).map(([, label]) => label),
              ].join(" · ")}
            </p>
            {canEdit && removing === rule.id && (
              <Form
                submit="Confirm unprotect"
                onSave={async () => {
                  await complete(
                    api.DELETE("/api/v1/projects/{id}/protected_refs/{pid}", {
                      params: { path: { id, pid: rule.id } },
                    }),
                  );
                  await refresh();
                }}
              >
                <p>Remove the protection rule for {rule.pattern}?</p>
                <Button
                  type="button"
                  variant="ghost"
                  onClick={() => {
                    setRemoving(undefined);
                  }}
                >
                  Cancel
                </Button>
              </Form>
            )}
          </Panel>
        ))
      )}
      <LoadMore list={list} />
    </>
  );
}
