"use client";
import { useState } from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  Check,
  Copy,
  Pause,
  Pencil,
  Play,
  Server,
  Trash2,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Alert, describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { TimeAgo } from "@/features/issues/components";
import { usePages, LoadMore } from "@/features/shared/pages";
import { api, complete, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import type { Runner } from "./model";

export type RunnerScope =
  | { kind: "project"; id: number }
  | { kind: "group"; id: number }
  | { kind: "instance" };

const runnersKey = (scope: RunnerScope) =>
  [
    "ci",
    "runners",
    scope.kind,
    scope.kind === "instance" ? 0 : scope.id,
  ] as const;

/** Job assignments do not trigger runner contact events. */
const WORKLOAD_POLL_MS = 10_000;
const OFFLINE_POLL_MS = 5 * 60 * 1000;

/** GitLab: a runner that has not contacted the server for 7 days is stale. */
export const STALE_AFTER = 7 * 24 * 3600 * 1000;
export type RunnerState = "online" | "offline" | "stale" | "never";
export function runnerState(
  runner: Pick<Runner, "online" | "contacted_at" | "created_at">,
  now = Date.now(),
): RunnerState {
  if (runner.online) return "online";
  if (!runner.contacted_at)
    return now - Date.parse(runner.created_at) > STALE_AFTER
      ? "stale"
      : "never";
  return now - Date.parse(runner.contacted_at) > STALE_AFTER
    ? "stale"
    : "offline";
}
const STATE_LABEL: Record<RunnerState, string> = {
  online: "Online",
  offline: "Offline",
  stale: "Stale",
  never: "Never contacted",
};
const STATE_STYLE: Record<RunnerState, string> = {
  online:
    "border-emerald-600/30 bg-emerald-50 text-emerald-800 dark:bg-emerald-400/10 dark:text-emerald-300",
  offline:
    "border-zinc-400/40 bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300",
  stale:
    "border-amber-600/30 bg-amber-50 text-amber-800 dark:bg-amber-400/10 dark:text-amber-300",
  never:
    "border-zinc-400/40 bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300",
};

export const runnerSchema = z.object({
  description: z.string().trim().max(255),
  tag_list: z
    .string()
    .transform((text) => [
      ...new Set(
        text
          .split(",")
          .map((tag) => tag.trim())
          .filter(Boolean),
      ),
    ])
    .pipe(
      z
        .array(
          z
            .string()
            .max(255)
            .regex(/^[^\s,]+$/, "Tags can’t contain spaces."),
        )
        .max(50),
    ),
  run_untagged: z.boolean(),
  access_level: z.enum(["not_protected", "ref_protected"]),
  maximum_timeout: z
    .string()
    .trim()
    .transform((text) => (text === "" ? 0 : Number(text)))
    .pipe(
      z
        .number()
        .int("Enter whole seconds.")
        .refine(
          (n) => n === 0 || (n >= 600 && n <= 2592000),
          "Enter 600 to 2,592,000 seconds, or leave it empty.",
        ),
    ),
});

function RunnerDialog({
  scope,
  runner,
  onClose,
}: {
  scope: RunnerScope;
  runner: Runner;
  onClose: () => void;
}) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const [draft, setDraft] = useState({
    description: runner.description,
    tag_list: runner.tag_list.join(", "),
    run_untagged: runner.run_untagged,
    access_level:
      runner.access_level === "ref_protected"
        ? "ref_protected"
        : "not_protected",
    maximum_timeout: runner.maximum_timeout
      ? String(runner.maximum_timeout)
      : "",
  });
  const [error, setError] = useState("");
  const save = useMutation({
    mutationFn: (body: Models["UpdateRunner"]) =>
      read(
        api.PUT("/api/v1/runners/{runner_id}", {
          params: { path: { runner_id: runner.id } },
          body,
        }),
      ),
    onSuccess: () => {
      toast.success("Runner #" + String(runner.id) + " updated.");
      void client.invalidateQueries({ queryKey: runnersKey(scope) });
      onClose();
    },
    onError: (failure) => {
      setError(describeFailure(failure));
    },
  });
  return (
    <Dialog.Root
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[92dvh] w-[min(94vw,32rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-y-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              Edit runner #{runner.id}
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="sr-only">
            Change the runner’s description, tags and limits.
          </Dialog.Description>
          <form
            method="post"
            className="grid gap-4"
            onSubmit={(event) => {
              event.preventDefault();
              const parsed = runnerSchema.safeParse(draft);
              if (!parsed.success) {
                setError(
                  parsed.error.issues[0]?.message ?? "Check your entries.",
                );
                return;
              }
              setError("");
              save.mutate(parsed.data);
            }}
          >
            <label className="grid gap-1.5">
              <span className="font-medium">Description</span>
              <Input
                value={draft.description}
                maxLength={255}
                onChange={(e) => {
                  setDraft({ ...draft, description: e.target.value });
                }}
              />
            </label>
            <label className="grid gap-1.5">
              <span className="font-medium">Tags</span>
              <Input
                value={draft.tag_list}
                className="font-mono"
                spellCheck={false}
                aria-describedby="runner-tags-hint"
                onChange={(e) => {
                  setDraft({ ...draft, tag_list: e.target.value });
                }}
              />
              <span id="runner-tags-hint" className="text-xs text-muted">
                Separate tags with commas, for example docker, linux.
              </span>
            </label>
            <label className="flex items-start gap-2">
              <input
                type="checkbox"
                className="mt-1 size-4 accent-indigo-600"
                checked={draft.run_untagged}
                onChange={(e) => {
                  setDraft({ ...draft, run_untagged: e.target.checked });
                }}
              />
              <span>
                Run untagged jobs
                <span className="block text-xs text-muted">
                  Use the runner for jobs without tags in addition to tagged
                  jobs.
                </span>
              </span>
            </label>
            <label className="flex items-start gap-2">
              <input
                type="checkbox"
                className="mt-1 size-4 accent-indigo-600"
                checked={draft.access_level === "ref_protected"}
                onChange={(e) => {
                  setDraft({
                    ...draft,
                    access_level: e.target.checked
                      ? "ref_protected"
                      : "not_protected",
                  });
                }}
              />
              <span>
                Protected
                <span className="block text-xs text-muted">
                  Use the runner only for jobs on protected branches and tags.
                </span>
              </span>
            </label>
            <label className="grid gap-1.5">
              <span className="font-medium">Maximum job timeout (seconds)</span>
              <Input
                value={draft.maximum_timeout}
                inputMode="numeric"
                aria-describedby="runner-timeout-hint"
                onChange={(e) => {
                  setDraft({ ...draft, maximum_timeout: e.target.value });
                }}
              />
              <span id="runner-timeout-hint" className="text-xs text-muted">
                At least 600 seconds. Leave empty for no limit.
              </span>
            </label>
            {error && <Alert>{error}</Alert>}
            <div className="flex gap-2">
              <Button type="submit" disabled={!hydrated || save.isPending}>
                {save.isPending ? "Saving…" : "Save changes"}
              </Button>
              <Dialog.Close asChild>
                <Button type="button" variant="outline">
                  Cancel
                </Button>
              </Dialog.Close>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

/** A project or group lists the runners it can use; it manages only its own. */
export function ownsRunner(
  scope: RunnerScope,
  runner: Pick<Runner, "runner_type">,
) {
  return (
    scope.kind === "instance" || runner.runner_type === scope.kind + "_type"
  );
}

const RUNNER_GROUPS = [
  { type: "project_type", title: "Assigned project runners" },
  { type: "group_type", title: "Group runners" },
  { type: "instance_type", title: "Instance runners" },
] as const;

function RunnerItem({ scope, runner }: { scope: RunnerScope; runner: Runner }) {
  const client = useQueryClient();
  const owned = ownsRunner(scope, runner);
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const state = runnerState(runner);
  const refresh = () =>
    client.invalidateQueries({ queryKey: runnersKey(scope) });
  const pause = useMutation({
    mutationFn: (paused: boolean) =>
      read(
        api.PUT("/api/v1/runners/{runner_id}", {
          params: { path: { runner_id: runner.id } },
          body: { paused },
        }),
      ),
    onSuccess: (updated) => {
      toast.success(
        "Runner #" +
          String(runner.id) +
          (updated.paused ? " paused." : " resumed."),
      );
      void refresh();
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  const destroy = useMutation({
    mutationFn: () =>
      complete(
        api.DELETE("/api/v1/runners/{runner_id}", {
          params: { path: { runner_id: runner.id } },
        }),
      ),
    onSuccess: () => {
      toast.success("Runner #" + String(runner.id) + " deleted.");
      void refresh();
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  return (
    <li className="grid gap-2 p-4" aria-label={"Runner #" + String(runner.id)}>
      <div className="flex flex-wrap items-center gap-2">
        <span
          className={cn(
            "inline-flex h-6 items-center gap-1 rounded-full border px-2 text-xs font-semibold",
            STATE_STYLE[state],
          )}
        >
          <span
            aria-hidden
            className={cn(
              "size-2 rounded-full",
              state === "online"
                ? "bg-emerald-500"
                : state === "stale"
                  ? "bg-amber-500"
                  : "bg-zinc-400",
            )}
          />
          {STATE_LABEL[state]}
        </span>
        {runner.paused && (
          <span className="inline-flex h-6 items-center gap-1 rounded-full border border-zinc-400/40 px-2 text-xs font-semibold">
            <Pause size={12} aria-hidden />
            Paused
          </span>
        )}
        {runner.running_jobs != null && (
          <span
            className={cn(
              "inline-flex h-6 items-center rounded-full border px-2 text-xs font-semibold tabular-nums",
              runner.running_jobs > 0
                ? "border-blue-600/30 bg-blue-50 text-blue-700 dark:bg-blue-400/10 dark:text-blue-400"
                : "border-line text-muted",
            )}
          >
            {runner.running_jobs > 0
              ? "Busy"
              : runner.online && !runner.paused
                ? "Free"
                : "Idle"}
            {" · "}
            {runner.running_jobs}/{runner.max_concurrent} slots used
          </span>
        )}
        <strong className="min-w-0 wrap-anywhere">
          #{runner.id} {runner.description || "(no description)"}
        </strong>
        <span className="font-mono text-xs text-muted">
          {runner.token_prefix}
        </span>
        {owned && (
          <div className="ml-auto flex gap-1.5">
            <Button
              variant="outline"
              size="icon"
              className="size-9"
              aria-label={
                (runner.paused ? "Resume" : "Pause") +
                " runner #" +
                String(runner.id)
              }
              title={runner.paused ? "Resume" : "Pause"}
              disabled={pause.isPending}
              onClick={() => {
                pause.mutate(!runner.paused);
              }}
            >
              {runner.paused ? <Play /> : <Pause />}
            </Button>
            <Button
              variant="outline"
              size="icon"
              className="size-9"
              aria-label={"Edit runner #" + String(runner.id)}
              title="Edit"
              onClick={() => {
                setEditing(true);
              }}
            >
              <Pencil />
            </Button>
            {deleting ? (
              <Button
                className="bg-red-600 hover:bg-red-700"
                disabled={destroy.isPending}
                onClick={() => {
                  destroy.mutate();
                }}
              >
                Confirm deletion
              </Button>
            ) : (
              <Button
                variant="outline"
                size="icon"
                className="size-9 text-red-700 dark:text-red-400"
                aria-label={"Delete runner #" + String(runner.id)}
                title="Delete"
                onClick={() => {
                  setDeleting(true);
                }}
              >
                <Trash2 />
              </Button>
            )}
          </div>
        )}
      </div>
      <dl className="flex flex-wrap gap-x-5 gap-y-1 text-xs text-muted">
        <div className="flex gap-1">
          <dt>Last contact:</dt>
          <dd>
            {runner.contacted_at ? (
              <TimeAgo value={runner.contacted_at} />
            ) : (
              "never"
            )}
          </dd>
        </div>
        {runner.version && (
          <div className="flex gap-1">
            <dt>Version:</dt>
            <dd>{runner.version}</dd>
          </div>
        )}
        {(runner.platform || runner.architecture) && (
          <div className="flex gap-1">
            <dt>Platform:</dt>
            <dd>
              {[runner.platform, runner.architecture].filter(Boolean).join("/")}
            </dd>
          </div>
        )}
        {runner.executors.length > 0 && (
          <div className="flex gap-1">
            <dt>Executors:</dt>
            <dd>{runner.executors.join(", ")}</dd>
          </div>
        )}
        {runner.running_jobs == null && (
          <div className="flex gap-1">
            <dt>Concurrent:</dt>
            <dd>{runner.max_concurrent}</dd>
          </div>
        )}
        {runner.ip_address && (
          <div className="flex gap-1">
            <dt>IP address:</dt>
            <dd className="font-mono">{runner.ip_address}</dd>
          </div>
        )}
        {runner.access_level === "ref_protected" && (
          <div>
            <dt className="sr-only">Access</dt>
            <dd>Protected refs only</dd>
          </div>
        )}
        {runner.run_untagged && (
          <div>
            <dt className="sr-only">Untagged jobs</dt>
            <dd>Runs untagged jobs</dd>
          </div>
        )}
        {runner.locked && (
          <div>
            <dt className="sr-only">Locked</dt>
            <dd>Locked to this project</dd>
          </div>
        )}
      </dl>
      {runner.tag_list.length > 0 && (
        <ul className="flex flex-wrap gap-1" aria-label="Tags">
          {runner.tag_list.map((tag) => (
            <li
              key={tag}
              className="rounded-full border border-line px-2 text-xs leading-5"
            >
              {tag}
            </li>
          ))}
        </ul>
      )}
      {editing && (
        <RunnerDialog
          scope={scope}
          runner={runner}
          onClose={() => {
            setEditing(false);
          }}
        />
      )}
    </li>
  );
}

function CopyButton({ text, label }: { text: string; label: string }) {
  const [copied, setCopied] = useState(false);
  return (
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
  );
}

/** The install commands of docs/DEPLOYMENT.md §7: the token goes into a file, never argv. */
export function registrationCommands(origin: string) {
  return [
    "sudo install -d -m 0700 /etc/bigit-runner",
    "# Paste the registration token, then press Ctrl-D:",
    "sudo sh -c 'umask 077; cat > /etc/bigit-runner/registration-token'",
    "sudo bigit-runner register --url " +
      origin +
      " --registration-token-file /etc/bigit-runner/registration-token \\",
    "     --executor docker --tags docker,linux --description build-01",
    "sudo systemctl enable --now bigit-runner",
  ].join("\n");
}

/** The heading level of a section directly below the page's own heading. */
export type HeadingLevel = 2 | 3;

function Registration({
  scope,
  heading: Heading,
}: {
  scope: RunnerScope;
  heading: "h2" | "h3";
}) {
  const [token, setToken] = useState<Models["RegistrationToken"]>();
  const [confirm, setConfirm] = useState(false);
  const reset = useMutation({
    mutationFn: () =>
      scope.kind === "project"
        ? read(
            api.POST("/api/v1/projects/{id}/runners/reset_registration_token", {
              params: { path: { id: String(scope.id) } },
            }),
          )
        : scope.kind === "group"
          ? read(
              api.POST("/api/v1/groups/{id}/runners/reset_registration_token", {
                params: { path: { id: String(scope.id) } },
              }),
            )
          : read(api.POST("/api/v1/runners/reset_registration_token")),
    onSuccess: (created) => {
      setToken(created);
      setConfirm(false);
    },
    onError: (error) => toast.error(describeFailure(error)),
  });
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  const commands = registrationCommands(origin);
  return (
    <Panel className="grid grid-cols-[minmax(0,1fr)] gap-3">
      <Heading className="flex items-center gap-2 font-semibold">
        <Server size={18} aria-hidden />
        Register a {scope.kind === "instance" ? "shared" : scope.kind} runner
      </Heading>
      <p className="text-sm text-muted">
        Install <code className="font-mono">bigit-runner</code> on the host,
        store the registration token in a protected file and register the
        runner:
      </p>
      <div className="flex items-start gap-2">
        <pre
          tabIndex={0}
          aria-label="Registration command"
          className="min-w-0 flex-1 overflow-x-auto rounded-lg bg-zinc-900 p-3 font-mono text-xs leading-5 text-zinc-100"
        >
          {commands}
        </pre>
        <CopyButton text={commands} label="Copy commands" />
      </div>
      {token ? (
        <div
          className="grid gap-2 rounded-lg border border-emerald-600/30 bg-emerald-50 p-3 dark:bg-emerald-400/10"
          role="status"
        >
          <p className="text-sm font-medium">
            Registration token (shown once; valid until{" "}
            <TimeAgo value={token.expires_at} prefix="" />
            ):
          </p>
          <div className="flex items-center gap-2">
            <code
              aria-label="Registration token"
              className="min-w-0 flex-1 rounded-md border border-line bg-panel px-3 py-2 font-mono text-sm break-all"
            >
              {token.token}
            </code>
            <CopyButton text={token.token} label="Copy registration token" />
          </div>
          <p className="text-xs text-muted">
            Copy it now: it can’t be shown again. Resetting it again revokes it.
          </p>
        </div>
      ) : confirm ? (
        <div className="flex flex-wrap items-center gap-2">
          <p className="text-sm">
            A new token revokes the previous registration token. Runners already
            registered keep working.
          </p>
          <Button
            disabled={reset.isPending}
            onClick={() => {
              reset.mutate();
            }}
          >
            {reset.isPending ? "Creating…" : "Create new token"}
          </Button>
          <Button
            variant="outline"
            onClick={() => {
              setConfirm(false);
            }}
          >
            Cancel
          </Button>
        </div>
      ) : (
        <Button
          variant="outline"
          className="justify-self-start"
          onClick={() => {
            setConfirm(true);
          }}
        >
          Reset registration token
        </Button>
      )}
    </Panel>
  );
}

/**
 * Runners of a project, a group or the instance, with registration.
 * `headingLevel` is the level of the component's own headings: 3 inside a
 * settings block (below its h2), 2 when the page's h1 is directly above.
 */
export function Runners({
  scope,
  headingLevel = 3,
}: {
  scope: RunnerScope;
  headingLevel?: HeadingLevel;
}) {
  const Heading = headingLevel === 2 ? "h2" : "h3";
  const runners = usePages<Runner>(
    runnersKey(scope),
    ({ cursor, per_page }) => {
      const query = { after: cursor, per_page };
      if (scope.kind === "project")
        return api.GET("/api/v1/projects/{id}/runners", {
          params: { path: { id: String(scope.id) }, query },
        });
      if (scope.kind === "group")
        return api.GET("/api/v1/groups/{id}/runners", {
          params: { path: { id: String(scope.id) }, query },
        });
      return api.GET("/api/v1/runners/all", { params: { query } });
    },
    {
      refetchInterval:
        scope.kind === "instance" ? WORKLOAD_POLL_MS : OFFLINE_POLL_MS,
    },
  );
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <Registration scope={scope} heading={Heading} />
      {runners.isPending ? (
        <Loading variant="page" />
      ) : runners.isError ? (
        <Retry error={runners.error} refetch={runners.refetch} />
      ) : runners.items.length ? (
        (scope.kind === "instance"
          ? [{ title: "Instance runners", items: runners.items }]
          : RUNNER_GROUPS.map((group) => ({
              title: group.title,
              items: runners.items.filter(
                (runner) => runner.runner_type === group.type,
              ),
            })).filter((group) => group.items.length > 0)
        ).map((group) => (
          <Panel key={group.title} className="p-0 sm:p-0">
            <Heading className="border-b border-line p-4 font-semibold">
              {group.title}
            </Heading>
            <ul className="divide-y divide-line" aria-label={group.title}>
              {group.items.map((runner) => (
                <RunnerItem key={runner.id} scope={scope} runner={runner} />
              ))}
            </ul>
          </Panel>
        ))
      ) : (
        <Panel className="py-8 text-center text-muted">
          No runners are registered here yet. Register one with the commands
          above.
        </Panel>
      )}
      <LoadMore list={runners} />
    </div>
  );
}
