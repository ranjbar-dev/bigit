"use client";
import { useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { Download, Info } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { useAccount } from "@/features/auth/account";
import { Field, Panel, Retry, Section, Alert } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { LoadMore, usePages } from "@/features/shared/pages";
import { failureText } from "@/features/content/ui";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { usePageTitle } from "@/features/shared/title";
import { importBody } from "./model";

type Source = "url" | "gitlab";

/** The tabs above "New project": create blank, or import. */
export function NewProjectTabs({ active }: { active: "blank" | "import" }) {
  const tabs = [
    { key: "blank", label: "Create blank project", href: "/projects/new" },
    { key: "import", label: "Import project", href: "/projects/import" },
  ];
  return (
    <nav aria-label="New project" className="flex gap-1 border-b border-line">
      {tabs.map((tab) => (
        <Link
          key={tab.key}
          href={tab.href}
          aria-current={tab.key === active ? "page" : undefined}
          className={cn(
            "-mb-px border-b-2 px-3 py-2 text-sm font-medium",
            tab.key === active
              ? "border-accent text-foreground"
              : "border-transparent text-muted hover:text-foreground",
          )}
        >
          {tab.label}
        </Link>
      ))}
    </nav>
  );
}

/** `/projects/import`: a repository by URL, or a project from a GitLab instance. */
export function ImportProject({ parent }: { parent?: string }) {
  usePageTitle("Import project", "New project");
  const router = useRouter();
  const hydrated = useHydrated();
  const user = useAccount();
  const groups = usePages<Models["Group"]>(["group", "list"], (query) =>
    api.GET("/api/v1/groups", { params: { query } }),
  );
  const [source, setSource] = useState<Source>("url");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const available = groups.items.filter((group) => group.access_level >= 40);
  const gitlab = source === "gitlab";
  return (
    <div className="grid min-w-0 gap-6">
      <NewProjectTabs active="import" />
      <Section
        title="Import project"
        description="Create a project from a repository on another server."
      >
        {groups.isPending ? (
          <Loading />
        ) : groups.isError ? (
          <Retry error={groups.error} refetch={groups.refetch} />
        ) : !available.length ? (
          <Panel className="grid max-w-xl justify-items-start gap-4">
            <LoadMore list={groups} />
            <p>Create a group before importing your first project.</p>
            <Button asChild>
              <Link href="/groups/new">New group</Link>
            </Button>
          </Panel>
        ) : (
          <Panel className="max-w-2xl">
            <form
              method="post"
              aria-label="Import project"
              onSubmit={(event) => {
                event.preventDefault();
                if (busy) return;
                const form = event.currentTarget;
                const result = importBody({
                  ...Object.fromEntries(new FormData(form)),
                  source,
                });
                if ("problem" in result) {
                  setError(result.problem);
                  return;
                }
                setBusy(true);
                setError("");
                read(api.POST("/api/v1/projects/import", { body: result.body }))
                  .then((created) => {
                    form
                      .querySelectorAll<HTMLInputElement>(
                        'input[type="password"]',
                      )
                      .forEach((input) => {
                        input.value = "";
                      });
                    router.push("/" + created.project.full_path + "/-/import");
                  })
                  .catch((failure: unknown) => {
                    setBusy(false);
                    setError(
                      failure instanceof ApiFailure && failure.status === 409
                        ? "A project with this path already exists in the group."
                        : failureText(failure),
                    );
                  });
              }}
            >
              <fieldset disabled={busy} className="grid min-w-0 gap-5">
                <fieldset className="grid gap-2">
                  <legend className="mb-1 font-medium">Import from</legend>
                  <div className="flex flex-wrap gap-2">
                    {(
                      [
                        ["url", "Repository by URL"],
                        ["gitlab", "GitLab"],
                      ] as const
                    ).map(([value, label]) => (
                      <label
                        key={value}
                        className={cn(
                          "flex cursor-pointer items-center gap-2 rounded-lg border px-3 py-2",
                          source === value
                            ? "border-accent bg-accent/5"
                            : "border-line",
                        )}
                      >
                        <input
                          type="radio"
                          name="import-source"
                          value={value}
                          checked={source === value}
                          onChange={() => {
                            setSource(value);
                            setError("");
                          }}
                          className="size-4 accent-indigo-600"
                        />
                        {label}
                      </label>
                    ))}
                  </div>
                </fieldset>
                <p className="flex items-start gap-2 rounded-lg border border-line bg-zinc-500/5 p-3 text-sm">
                  <Info
                    size={16}
                    className="mt-0.5 shrink-0 text-accent"
                    aria-hidden
                  />
                  {gitlab
                    ? "Imports the repository, labels, milestones, issues and merge requests (with their comments) through the GitLab API. Git LFS objects are not imported."
                    : "Imports the repository only: branches, tags and commits. Issues and merge requests are imported only from GitLab. Git LFS objects are not imported."}
                </p>
                <Field
                  label={gitlab ? "GitLab instance URL" : "Git repository URL"}
                  hint={
                    gitlab
                      ? "For example https://gitlab.example.com."
                      : "An HTTPS URL, for example https://example.com/group/project.git."
                  }
                >
                  <Input
                    key={source}
                    name="url"
                    type="url"
                    required
                    maxLength={2048}
                    spellCheck={false}
                    className="font-mono"
                  />
                </Field>
                {gitlab && (
                  <Field
                    label="GitLab project"
                    hint="The project’s full path (group/project) or its numeric ID."
                  >
                    <Input
                      name="source_project"
                      required
                      spellCheck={false}
                      className="font-mono"
                    />
                  </Field>
                )}
                <div
                  className={cn(
                    "grid items-start gap-4",
                    !gitlab && "sm:grid-cols-2",
                  )}
                >
                  {!gitlab && (
                    <Field label="Username (optional)">
                      <Input
                        name="username"
                        autoComplete="off"
                        spellCheck={false}
                        maxLength={255}
                      />
                    </Field>
                  )}
                  <Field
                    label={
                      gitlab
                        ? "Personal access token"
                        : "Password or access token (optional)"
                    }
                    hint={
                      gitlab
                        ? "Needs the read_api and read_repository scopes. Used only for this import and deleted when it ends."
                        : "Used only for this import and deleted when it ends."
                    }
                  >
                    <Input
                      name="password"
                      type="password"
                      autoComplete="new-password"
                      required={gitlab}
                      maxLength={1024}
                    />
                  </Field>
                </div>
                <div className="grid items-start gap-4 border-t border-line pt-5 sm:grid-cols-2">
                  <Field label="Project name">
                    <Input
                      name="name"
                      required
                      maxLength={128}
                      autoComplete="off"
                    />
                  </Field>
                  <Field label="Project namespace">
                    <Select
                      name="namespace_id"
                      defaultValue={parent ?? ""}
                      required
                    >
                      <option value="" disabled>
                        Select a group
                      </option>
                      {available.map((group) => (
                        <option key={group.id} value={group.namespace_id}>
                          {group.full_path}
                        </option>
                      ))}
                    </Select>
                  </Field>
                  <Field
                    label="Project path"
                    hint="Use lowercase letters, numbers, hyphens and underscores."
                  >
                    <Input
                      name="path"
                      required
                      maxLength={63}
                      autoComplete="off"
                      spellCheck={false}
                      className="font-mono"
                    />
                  </Field>
                  <Field label="Visibility">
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
                </div>
                <LoadMore list={groups} />
                {error && <Alert>{error}</Alert>}
                <Button
                  type="submit"
                  className="justify-self-start"
                  disabled={busy || !hydrated}
                >
                  <Download />
                  {busy ? "Starting import…" : "Import project"}
                </Button>
              </fieldset>
            </form>
          </Panel>
        )}
      </Section>
    </div>
  );
}
