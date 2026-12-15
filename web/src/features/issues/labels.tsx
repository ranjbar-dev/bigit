"use client";
import { useId, useState } from "react";
import Link from "next/link";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Pencil, Plus, Search, Tag, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Alert, describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { api, ApiFailure, complete, read } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { Breadcrumbs, LabelChip } from "./components";
import {
  filterSearch,
  hexColor,
  LABEL_COLORS,
  parseFilters,
  projectLink,
  readableText,
  REPORTER,
  type Label,
} from "./model";
import { keys, useLabels, type Owner } from "./queries";

const labelSchema = z.object({
  name: z
    .string()
    .trim()
    .min(1, "A title is required.")
    .max(255, "Titles can have at most 255 characters.")
    .refine(
      (name) => !name.includes(","),
      "Label titles can’t contain commas.",
    ),
  description: z
    .string()
    .max(500, "Descriptions can have at most 500 characters."),
  color: z
    .string()
    .transform((value) => hexColor(value) ?? "")
    .pipe(z.string().min(1, "Use a hex colour such as #6699cc.")),
});

function labelFailure(error: unknown) {
  if (error instanceof ApiFailure && error.status === 409)
    return "A label with this title already exists.";
  return describeFailure(error);
}

/** Ancestor groups of a project (id → path), for links to inherited labels. */
export function useAncestors(path: string) {
  return useQuery({
    queryKey: ["ancestors", path],
    staleTime: 60000,
    queryFn: async () => {
      const segments = path.split("/").slice(0, -1);
      const groups = await Promise.all(
        segments.map((_, i) =>
          api
            .GET("/api/v1/groups/{id}", {
              params: { path: { id: segments.slice(0, i + 1).join("/") } },
            })
            .then(({ data }) => data),
        ),
      );
      return new Map(
        groups.flatMap((group) =>
          group ? [[group.id, group.full_path] as const] : [],
        ),
      );
    },
  });
}

/** `/<project>/-/labels` and `/<group>/-/labels`. */
export function LabelsPage({ owner }: { owner: Owner }) {
  const labels = useLabels(owner);
  const client = useQueryClient();
  const [search, setSearch] = useState("");
  const [editing, setEditing] = useState<Label | "new">();
  const [removing, setRemoving] = useState<number>();
  const ancestors = useAncestors(owner.item.full_path);
  const item = owner.item;
  const writable =
    item.access_level >= REPORTER && !("archived" in item && item.archived);
  const own = (label: Label) =>
    owner.kind === "project"
      ? label.project_id === item.id
      : label.group_id === item.id;
  const term = search.trim().toLowerCase();
  const shown = (labels.data ?? []).filter(
    (label) =>
      label.name.toLowerCase().includes(term) ||
      label.description.toLowerCase().includes(term),
  );
  const mine = shown.filter(own);
  const inherited = shown.filter((label) => !own(label));
  async function remove(label: Label) {
    const params = { path: { id: String(item.id), label_id: label.id } };
    try {
      await complete(
        owner.kind === "project"
          ? api.DELETE("/api/v1/projects/{id}/labels/{label_id}", { params })
          : api.DELETE("/api/v1/groups/{id}/labels/{label_id}", { params }),
      );
      toast.success("Label " + label.name + " deleted");
    } catch (error) {
      toast.error("The label couldn’t be deleted. " + describeFailure(error));
    } finally {
      setRemoving(undefined);
      await client.invalidateQueries({ queryKey: keys.labels(owner) });
    }
  }
  const row = (label: Label, manage: boolean, group?: string) => (
    <li key={label.id} className="grid gap-3 p-4">
      <div className="flex flex-wrap items-center gap-3">
        <div className="grid min-w-0 flex-[1_1_100%] gap-1 sm:flex-1 sm:grid-cols-[minmax(10rem,16rem)_1fr] sm:items-center sm:gap-4">
          <span className="min-w-0">
            <LabelChip label={label} />
          </span>
          <span className="text-muted wrap-anywhere">
            {label.description || (
              <span className="sr-only">No description</span>
            )}
            {group && (
              <span className="block text-xs">
                From group{" "}
                <Link
                  className="text-accent hover:underline"
                  href={"/" + group + "/-/labels"}
                >
                  {group}
                </Link>
              </span>
            )}
          </span>
        </div>
        <div className="-ml-3 flex flex-wrap items-center gap-1 sm:ml-0">
          {owner.kind === "project" && (
            <Button asChild variant="ghost" className="h-9 px-3">
              <Link
                href={
                  projectLink(item, "issues") +
                  filterSearch({
                    ...parseFilters(new URLSearchParams()),
                    labels: [label.name],
                  })
                }
              >
                Issues
              </Link>
            </Button>
          )}
          {manage && (
            <>
              <Button
                variant="ghost"
                className="h-9 px-3"
                aria-label={"Edit label " + label.name}
                onClick={() => {
                  setEditing(label);
                }}
              >
                <Pencil />
                Edit
              </Button>
              <Button
                variant="ghost"
                className="h-9 px-3 text-red-700 dark:text-red-300"
                aria-label={"Delete label " + label.name}
                onClick={() => {
                  setRemoving(label.id);
                }}
              >
                <Trash2 />
                Delete
              </Button>
            </>
          )}
        </div>
      </div>
      {editing !== "new" && editing?.id === label.id && (
        <LabelForm
          owner={owner}
          label={label}
          onDone={() => {
            setEditing(undefined);
          }}
        />
      )}
      {removing === label.id && (
        <div
          role="alertdialog"
          aria-label={"Delete label " + label.name}
          className="flex flex-wrap items-center gap-2 rounded-lg border border-red-500/30 bg-red-500/5 p-3"
        >
          <span className="mr-auto">
            Delete {label.name}? It is removed from every issue that has it.
          </span>
          <Button
            autoFocus
            className="bg-red-600 hover:bg-red-700"
            onClick={() => {
              void remove(label);
            }}
          >
            Delete label
          </Button>
          <Button
            variant="ghost"
            onClick={() => {
              setRemoving(undefined);
            }}
          >
            Cancel
          </Button>
        </div>
      )}
    </li>
  );
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={item.full_path} trail={[{ label: "Labels" }]} />
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="grid gap-1">
          <h1 className="text-2xl font-semibold tracking-tight">Labels</h1>
          <p className="text-muted">
            Labels can be applied to issues
            {owner.kind === "group" ? " in every project of this group" : ""}.
            Use <code>scope::value</code> titles for mutually exclusive labels.
          </p>
        </div>
        {writable && (
          <Button
            onClick={() => {
              setEditing("new");
            }}
          >
            <Plus />
            New label
          </Button>
        )}
      </div>
      {editing === "new" && (
        <Panel>
          <LabelForm
            owner={owner}
            onDone={() => {
              setEditing(undefined);
            }}
          />
        </Panel>
      )}
      {labels.isPending ? (
        <Loading />
      ) : labels.isError ? (
        <Retry error={labels.error} refetch={labels.refetch} />
      ) : !labels.data.length ? (
        <Panel className="grid justify-items-center gap-3 py-14 text-center">
          <Tag className="text-accent" size={36} aria-hidden />
          <h2 className="text-lg font-semibold">
            Use labels to organize issues
          </h2>
          <p className="max-w-md text-muted">
            Labels help you categorize and filter issues, and scoped labels
            track workflow states.
          </p>
          {writable && (
            <Button
              onClick={() => {
                setEditing("new");
              }}
            >
              New label
            </Button>
          )}
        </Panel>
      ) : (
        <>
          <div className="relative max-w-sm">
            <Search
              size={16}
              aria-hidden
              className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
            />
            <Input
              type="search"
              aria-label="Filter labels"
              placeholder="Filter labels"
              value={search}
              onChange={(event) => {
                setSearch(event.target.value);
              }}
              className="pl-9"
            />
          </div>
          {!mine.length && !inherited.length && (
            <p className="text-muted">No labels match your filter.</p>
          )}
          {mine.length > 0 && (
            <Panel className="p-0 sm:p-0">
              <h2 className="border-b border-line p-4 font-semibold">
                {owner.kind === "project" ? "Project labels" : "Group labels"}
              </h2>
              <ul className="divide-y divide-line">
                {mine.map((label) => row(label, writable))}
              </ul>
            </Panel>
          )}
          {inherited.length > 0 && (
            <Panel className="p-0 sm:p-0">
              <div className="grid gap-1 border-b border-line p-4">
                <h2 className="font-semibold">
                  Labels inherited from parent groups
                </h2>
                <p className="text-xs text-muted">
                  Manage these labels on the group’s Labels page.
                </p>
              </div>
              <ul className="divide-y divide-line">
                {inherited.map((label) =>
                  row(
                    label,
                    false,
                    label.group_id != null
                      ? ancestors.data?.get(label.group_id)
                      : undefined,
                  ),
                )}
              </ul>
            </Panel>
          )}
        </>
      )}
    </div>
  );
}

/** Create or edit a label, with a colour picker and a live, contrast-safe preview. */
export function LabelForm({
  owner,
  label,
  onDone,
}: {
  owner: Owner;
  label?: Label;
  onDone: () => void;
}) {
  const client = useQueryClient();
  const [name, setName] = useState(label?.name ?? "");
  const [description, setDescription] = useState(label?.description ?? "");
  const [color, setColor] = useState(label?.color ?? "#6699cc");
  const [error, setError] = useState("");
  const [saving, setSaving] = useState(false);
  const id = useId();
  const valid = hexColor(color);
  async function save() {
    const parsed = labelSchema.safeParse({ name, description, color });
    if (!parsed.success) {
      setError(parsed.error.issues[0]?.message ?? "Check your entries.");
      return;
    }
    setError("");
    setSaving(true);
    const path = { id: String(owner.item.id) };
    try {
      if (label) {
        const params = { path: { ...path, label_id: label.id } };
        await read(
          owner.kind === "project"
            ? api.PATCH("/api/v1/projects/{id}/labels/{label_id}", {
                params,
                body: parsed.data,
              })
            : api.PATCH("/api/v1/groups/{id}/labels/{label_id}", {
                params,
                body: parsed.data,
              }),
        );
      } else {
        await read(
          owner.kind === "project"
            ? api.POST("/api/v1/projects/{id}/labels", {
                params: { path },
                body: parsed.data,
              })
            : api.POST("/api/v1/groups/{id}/labels", {
                params: { path },
                body: parsed.data,
              }),
        );
      }
      await client.invalidateQueries({ queryKey: keys.labels(owner) });
      if (owner.kind === "project")
        await client.invalidateQueries({
          queryKey: keys.issues(owner.item.id),
        });
      toast.success(label ? "Label updated" : "Label created");
      onDone();
    } catch (failure) {
      setError(labelFailure(failure));
    } finally {
      setSaving(false);
    }
  }
  return (
    <form
      aria-label={label ? "Edit label" : "New label"}
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (!saving) void save();
      }}
    >
      <fieldset disabled={saving} className="grid min-w-0 gap-4 sm:grid-cols-2">
        <label className="grid gap-1.5">
          <span className="font-medium">Title</span>
          <Input
            value={name}
            required
            maxLength={255}
            autoFocus
            onChange={(event) => {
              setName(event.target.value);
            }}
          />
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Description (optional)</span>
          <Input
            value={description}
            maxLength={500}
            onChange={(event) => {
              setDescription(event.target.value);
            }}
          />
        </label>
        <div className="grid gap-2 sm:col-span-2">
          <label htmlFor={id} className="font-medium">
            Background color
          </label>
          <div className="flex flex-wrap items-center gap-2">
            <input
              type="color"
              aria-label="Pick a color"
              value={valid ?? "#6699cc"}
              onChange={(event) => {
                setColor(event.target.value);
              }}
              className="h-10 w-12 cursor-pointer rounded-lg border border-line bg-panel p-1"
            />
            <Input
              id={id}
              value={color}
              maxLength={7}
              spellCheck={false}
              aria-invalid={!valid || undefined}
              aria-describedby={id + "-hint"}
              className="w-32 font-mono"
              onChange={(event) => {
                setColor(event.target.value);
              }}
            />
            <span id={id + "-hint"} className="text-xs text-muted">
              A hex colour such as #6699cc, or choose one below.
            </span>
          </div>
          <div
            role="group"
            aria-label="Suggested colors"
            className="flex flex-wrap gap-1.5"
          >
            {LABEL_COLORS.map((swatch) => (
              <button
                key={swatch}
                type="button"
                aria-label={"Use color " + swatch}
                aria-pressed={valid === swatch}
                title={swatch}
                onClick={() => {
                  setColor(swatch);
                }}
                className={cn(
                  "size-7 cursor-pointer rounded-md border border-black/10 dark:border-white/20",
                  valid === swatch &&
                    "ring-2 ring-accent ring-offset-2 ring-offset-panel",
                )}
                style={{ backgroundColor: swatch }}
              />
            ))}
          </div>
        </div>
        <div className="grid gap-1.5 sm:col-span-2">
          <span className="font-medium">Preview</span>
          <span>
            <LabelChip
              label={{
                name: name.trim() || "Label title",
                color: valid ?? "#6699cc",
                text_color: readableText(valid ?? "#6699cc"),
                description,
              }}
            />
          </span>
        </div>
      </fieldset>
      {error && <Alert>{error}</Alert>}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={saving}>
          {saving ? "Saving…" : label ? "Save changes" : "Create label"}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
