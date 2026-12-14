"use client";
import { useEffect, useState, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Copy, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Alert,
  describeFailure,
  Panel,
  Retry,
  Skeleton,
} from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import {
  projectLink,
  readAll,
  type Group,
  type Project,
} from "@/features/issues/model";
import { api, complete, read, type Models } from "@/lib/api/client";
import { MAINTAINER, OWNER } from "./model";
import { Runners } from "./runners";
import { Variables } from "./variables";

/** A GitLab settings block: a title, a one-line description and an Expand toggle. */
export function SettingsBlock({
  id,
  title,
  description,
  children,
  open: initial = false,
}: {
  id: string;
  title: string;
  description: string;
  children: ReactNode;
  open?: boolean;
}) {
  const [open, setOpen] = useState(initial);
  useEffect(() => {
    if (location.hash === "#" + id) setOpen(true);
  }, [id]);
  return (
    <section
      id={id}
      aria-labelledby={id + "-title"}
      className="grid grid-cols-[minmax(0,1fr)] gap-4 border-b border-line pb-6"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="grid min-w-0 gap-1">
          <h2 id={id + "-title"} className="text-lg font-semibold">
            {title}
          </h2>
          <p className="text-sm text-muted">{description}</p>
        </div>
        <Button
          variant="outline"
          aria-expanded={open}
          aria-controls={id + "-content"}
          onClick={() => {
            setOpen(!open);
          }}
        >
          {open ? "Collapse" : "Expand"}
        </Button>
      </div>
      <div id={id + "-content"} hidden={!open}>
        {open && children}
      </div>
    </section>
  );
}

export const generalSchema = z.object({
  ci_config_path: z
    .string()
    .trim()
    .min(1, "Enter the path of the configuration file.")
    .max(255)
    .refine(
      (path) =>
        !path.startsWith("/") &&
        !path.split("/").some((part) => part === ".." || part === "."),
      "Enter a path relative to the repository root.",
    ),
  build_timeout: z.coerce
    .number()
    .int("Enter whole minutes.")
    .min(10, "The timeout must be at least 10 minutes.")
    .max(43200, "The timeout can be at most 30 days."),
  auto_cancel_pending_pipelines: z.boolean(),
});

function GeneralPipelines({ project }: { project: Project }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const key = ["ci", project.id, "settings"];
  const settings = useQuery({
    queryKey: key,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/ci/settings", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  const [draft, setDraft] = useState<{
    ci_config_path: string;
    build_timeout: string;
    auto_cancel_pending_pipelines: boolean;
  }>();
  const [error, setError] = useState("");
  const save = useMutation({
    mutationFn: (body: Models["UpdateCiSettings"]) =>
      read(
        api.PUT("/api/v1/projects/{id}/ci/settings", {
          params: { path: { id: String(project.id) } },
          body,
        }),
      ),
    onSuccess: (saved) => {
      client.setQueryData(key, saved);
      void client.invalidateQueries({ queryKey: ["ci", project.id, "config"] });
      setDraft(undefined);
      toast.success("Pipeline settings saved.");
    },
    onError: (failure) => {
      setError(describeFailure(failure));
    },
  });
  if (settings.isPending) return <Skeleton />;
  if (settings.isError)
    return <Retry error={settings.error} refetch={settings.refetch} />;
  const value = draft ?? {
    ci_config_path: settings.data.ci_config_path,
    build_timeout: String(Math.round(settings.data.build_timeout / 60)),
    auto_cancel_pending_pipelines: settings.data.auto_cancel_pending_pipelines,
  };
  return (
    <form
      method="post"
      aria-label="General pipeline settings"
      className="grid max-w-2xl gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        const parsed = generalSchema.safeParse(value);
        if (!parsed.success) {
          setError(parsed.error.issues[0]?.message ?? "Check your entries.");
          return;
        }
        setError("");
        save.mutate({
          ci_config_path: parsed.data.ci_config_path,
          build_timeout: parsed.data.build_timeout * 60,
          auto_cancel_pending_pipelines:
            parsed.data.auto_cancel_pending_pipelines,
        });
      }}
    >
      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-1 size-4 accent-indigo-600"
          checked={value.auto_cancel_pending_pipelines}
          onChange={(event) => {
            setDraft({
              ...value,
              auto_cancel_pending_pipelines: event.target.checked,
            });
          }}
        />
        <span>
          Auto-cancel redundant pipelines
          <span className="block text-xs text-muted">
            New pipelines cancel older, still running pipelines on the same
            branch (interruptible jobs only).
          </span>
        </span>
      </label>
      <label className="grid gap-1.5">
        <span className="font-medium">CI/CD configuration file</span>
        <Input
          value={value.ci_config_path}
          placeholder=".bigit-ci.yml"
          className="font-mono"
          spellCheck={false}
          aria-describedby="ci-path-hint"
          onChange={(event) => {
            setDraft({ ...value, ci_config_path: event.target.value });
          }}
        />
        <span id="ci-path-hint" className="text-xs text-muted">
          The path of the configuration in the repository, relative to its root.
          The default is .bigit-ci.yml (.gitlab-ci.yml is read when it does not
          exist).
        </span>
      </label>
      <label className="grid gap-1.5">
        <span className="font-medium">Timeout (minutes)</span>
        <Input
          value={value.build_timeout}
          inputMode="numeric"
          className="max-w-40"
          aria-describedby="ci-timeout-hint"
          onChange={(event) => {
            setDraft({ ...value, build_timeout: event.target.value });
          }}
        />
        <span id="ci-timeout-hint" className="text-xs text-muted">
          Jobs running longer are stopped. Runners and jobs can set a shorter
          timeout.
        </span>
      </label>
      {error && <Alert>{error}</Alert>}
      <Button
        type="submit"
        className="justify-self-start"
        disabled={!hydrated || save.isPending || !draft}
      >
        {save.isPending ? "Saving…" : "Save changes"}
      </Button>
    </form>
  );
}

function Copyable({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="flex items-start gap-2">
      <pre
        tabIndex={0}
        aria-label={label}
        className="min-w-0 flex-1 overflow-x-auto rounded-lg bg-zinc-900 p-3 font-mono text-xs leading-5 text-zinc-100"
      >
        {text}
      </pre>
      <Button
        type="button"
        variant="outline"
        size="icon"
        className="size-9 shrink-0"
        aria-label={copied ? "Copied" : label}
        title={label}
        onClick={() => {
          void navigator.clipboard.writeText(text).then(() => {
            setCopied(true);
            setTimeout(() => {
              setCopied(false);
            }, 2000);
          });
        }}
      >
        {copied ? <Check /> : <Copy />}
      </Button>
    </div>
  );
}

/** The trigger call without the token in the URL or argv: it comes from `$TRIGGER_TOKEN`. */
export function triggerExample(origin: string, project: number, ref: string) {
  return [
    "curl --fail --request POST \\",
    '     --header "Content-Type: application/json" \\',
    '     --data "{\\"token\\": \\"$TRIGGER_TOKEN\\", \\"ref\\": \\"' +
      ref +
      '\\"}" \\',
    "     " +
      origin +
      "/api/v1/projects/" +
      String(project) +
      "/trigger/pipeline",
  ].join("\n");
}

function Triggers({ project }: { project: Project }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const key = ["ci", project.id, "triggers"];
  const triggers = useQuery({
    queryKey: key,
    queryFn: () =>
      readAll<Models["TriggerToken"]>((cursor) =>
        api.GET("/api/v1/projects/{id}/triggers", {
          params: {
            path: { id: String(project.id) },
            query: cursor ? { after: cursor } : undefined,
          },
        }),
      ),
  });
  const [description, setDescription] = useState("");
  const [created, setCreated] = useState<Models["TriggerToken"]>();
  const [deleting, setDeleting] = useState<number>();
  const create = useMutation({
    mutationFn: () =>
      read(
        api.POST("/api/v1/projects/{id}/triggers", {
          params: { path: { id: String(project.id) } },
          body: { description: description.trim() },
        }),
      ),
    onSuccess: (token) => {
      setCreated(token);
      setDescription("");
      void client.invalidateQueries({ queryKey: key });
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  const remove = useMutation({
    mutationFn: (id: number) =>
      complete(
        api.DELETE("/api/v1/projects/{id}/triggers/{trigger_id}", {
          params: { path: { id: String(project.id), trigger_id: id } },
        }),
      ),
    onSuccess: () => {
      toast.success("Trigger token revoked.");
      setDeleting(undefined);
      void client.invalidateQueries({ queryKey: key });
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <form
        method="post"
        className="flex flex-wrap items-end gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          if (!description.trim()) return;
          create.mutate();
        }}
      >
        <label className="grid min-w-60 flex-1 gap-1.5 sm:max-w-md">
          <span className="font-medium">Description</span>
          <Input
            value={description}
            required
            maxLength={255}
            onChange={(event) => {
              setDescription(event.target.value);
            }}
          />
        </label>
        <Button
          type="submit"
          disabled={!hydrated || create.isPending || !description.trim()}
        >
          Create pipeline trigger token
        </Button>
      </form>
      {created?.token && (
        <div
          role="status"
          className="grid gap-2 rounded-lg border border-emerald-600/30 bg-emerald-50 p-3 dark:bg-emerald-400/10"
        >
          <p className="text-sm font-medium">
            New trigger token for “{created.description}” (shown once):
          </p>
          <Copyable text={created.token} label="Copy trigger token" />
          <p className="text-xs text-muted">
            Store it as a secret, for example in the TRIGGER_TOKEN environment
            variable.
          </p>
        </div>
      )}
      {triggers.isPending ? (
        <Skeleton />
      ) : triggers.isError ? (
        <Retry error={triggers.error} refetch={triggers.refetch} />
      ) : triggers.data.length ? (
        <Panel className="relative overflow-x-auto p-0 sm:p-0">
          <table className="w-full min-w-[36rem] text-sm">
            <caption className="sr-only">Pipeline trigger tokens</caption>
            <thead className="border-b border-line text-left text-xs text-muted">
              <tr>
                <th className="p-3 font-semibold">Token</th>
                <th className="p-3 font-semibold">Description</th>
                <th className="p-3 font-semibold">Owner</th>
                <th className="p-3 font-semibold">Last used</th>
                <th className="p-3">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {triggers.data.map((trigger) => (
                <tr key={trigger.id}>
                  <td className="p-3 font-mono text-xs">
                    {trigger.token_prefix}…
                  </td>
                  <td className="p-3">{trigger.description}</td>
                  <td className="p-3">{trigger.owner.name}</td>
                  <td className="p-3">
                    {trigger.last_used ? (
                      <TimeAgo value={trigger.last_used} />
                    ) : (
                      "Never"
                    )}
                  </td>
                  <td className="p-3 text-right">
                    {deleting === trigger.id ? (
                      <Button
                        className="bg-red-600 hover:bg-red-700"
                        disabled={remove.isPending}
                        onClick={() => {
                          remove.mutate(trigger.id);
                        }}
                      >
                        Revoke
                      </Button>
                    ) : (
                      <Button
                        variant="ghost"
                        size="icon"
                        aria-label={"Revoke trigger " + trigger.description}
                        onClick={() => {
                          setDeleting(trigger.id);
                        }}
                      >
                        <Trash2 />
                      </Button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </Panel>
      ) : (
        <p className="text-muted">No trigger tokens have been created yet.</p>
      )}
      <div className="grid gap-2">
        <h3 className="font-semibold">Use cURL</h3>
        <p className="text-sm text-muted">
          Export the token as TRIGGER_TOKEN, then start a pipeline for a branch
          or tag:
        </p>
        <Copyable
          text={triggerExample(origin, project.id, project.default_branch)}
          label="Copy cURL example"
        />
      </div>
    </div>
  );
}

export function badgeSnippets(
  origin: string,
  project: Pick<Project, "id" | "full_path" | "default_branch">,
) {
  const image =
    origin +
    "/api/v1/projects/" +
    String(project.id) +
    "/badges/pipeline.svg?ref=" +
    encodeURIComponent(project.default_branch);
  const target =
    origin +
    projectLink(project, "pipelines") +
    "?ref=" +
    encodeURIComponent(project.default_branch);
  return {
    image,
    target,
    markdown: "[![pipeline status](" + image + ")](" + target + ")",
    html:
      '<a href="' +
      target +
      '"><img alt="pipeline status" src="' +
      image +
      '" /></a>',
  };
}

function Badge({ project }: { project: Project }) {
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  const badge = badgeSnippets(origin, project);
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-3">
      <p className="text-sm text-muted">
        The newest pipeline status of{" "}
        <code className="font-mono">{project.default_branch}</code>. The badge
        follows the project’s visibility: it shows only to people who can see
        this project.
      </p>
      {/* eslint-disable-next-line @next/next/no-img-element -- an SVG served by the API, not an optimizable asset */}
      <img
        src={badge.image}
        alt={"Pipeline status of " + project.default_branch}
        className="h-5 w-fit"
      />
      <h3 className="text-sm font-semibold">Markdown</h3>
      <Copyable text={badge.markdown} label="Copy Markdown" />
      <h3 className="text-sm font-semibold">HTML</h3>
      <Copyable text={badge.html} label="Copy HTML" />
    </div>
  );
}

/** `/<project>/-/settings/ci_cd` (GitLab: Settings > CI/CD). */
export function ProjectCiSettings({ project }: { project: Project }) {
  const trail = [{ label: "Settings" }, { label: "CI/CD" }];
  if (project.access_level < MAINTAINER)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={project.full_path} trail={trail} />
        <Alert>
          Only project Maintainers and Owners can change CI/CD settings.
        </Alert>
      </div>
    );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-6">
      <Breadcrumbs path={project.full_path} trail={trail} />
      <h1 className="text-2xl font-semibold tracking-tight">CI/CD Settings</h1>
      <SettingsBlock
        id="general-pipelines"
        title="General pipelines"
        description="Customize the CI/CD configuration path, timeout and auto-cancellation."
      >
        <GeneralPipelines project={project} />
      </SettingsBlock>
      <SettingsBlock
        id="runners"
        title="Runners"
        description="Runners are processes that pick up and run CI/CD jobs."
      >
        <Runners scope={{ kind: "project", id: project.id }} />
      </SettingsBlock>
      <SettingsBlock
        id="variables"
        title="Variables"
        description="Variables can be accidentally exposed in a job log or maliciously sent to a third-party server. Masking reduces the risk."
      >
        <Variables scope={{ kind: "project", id: project.id }} />
      </SettingsBlock>
      <SettingsBlock
        id="pipeline-triggers"
        title="Pipeline trigger tokens"
        description="Trigger a pipeline for a branch or tag by generating a trigger token and using it with an API call."
      >
        <Triggers project={project} />
      </SettingsBlock>
      <SettingsBlock
        id="pipeline-badge"
        title="Pipeline status badge"
        description="Embed the pipeline status in a README or a website."
      >
        <Badge project={project} />
      </SettingsBlock>
    </div>
  );
}

/** `/<group>/-/settings/ci_cd`: variables (Maintainer) and runners (Owner). */
export function GroupCiSettings({ group }: { group: Group }) {
  const trail = [{ label: "Settings" }, { label: "CI/CD" }];
  if (group.access_level < MAINTAINER)
    return (
      <div className="grid gap-5">
        <Breadcrumbs path={group.full_path} trail={trail} />
        <Alert>
          Only group Maintainers and Owners can change CI/CD settings.
        </Alert>
      </div>
    );
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-6">
      <Breadcrumbs path={group.full_path} trail={trail} />
      <h1 className="text-2xl font-semibold tracking-tight">CI/CD Settings</h1>
      <SettingsBlock
        id="variables"
        title="Variables"
        description="Group variables are passed to every project of the group and its subgroups."
        open
      >
        <Variables scope={{ kind: "group", id: group.id }} />
      </SettingsBlock>
      {group.access_level >= OWNER && (
        <SettingsBlock
          id="runners"
          title="Runners"
          description="Group runners pick up jobs of every project in the group."
        >
          <Runners scope={{ kind: "group", id: group.id }} />
        </SettingsBlock>
      )}
    </div>
  );
}
