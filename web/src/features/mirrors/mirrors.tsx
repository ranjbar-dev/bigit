"use client";
import { useId, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowDownToLine,
  ArrowUpFromLine,
  CircleAlert,
  CircleCheck,
  CircleDashed,
  FolderSync,
  LoaderCircle,
  Pencil,
  RefreshCw,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import { type Project } from "@/features/issues/model";
import { Alert, Panel, Retry, rateLimited } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { Confirm, failureText } from "@/features/content/ui";
import { api, ApiFailure, complete, read } from "@/lib/api/client";
import { useLiveFallback } from "@/features/shared/events";
import { cn } from "@/lib/utils";
import {
  emptyForm,
  formOf,
  mirrorBody,
  STATUS_TEXT,
  type Mirror,
  type MirrorForm,
} from "./model";

const key = (project: number) => ["mirrors", project] as const;

/** `/-/settings/mirroring` (GitLab: Settings > Repository > Mirroring repositories). */
export function Mirroring({ project }: { project: Project }) {
  const client = useQueryClient();
  const poll = useLiveFallback(
    ["project:" + String(project.id) + ":mirrors"],
    true,
  );
  const mirrors = useQuery({
    queryKey: key(project.id),
    enabled: project.access_level >= 40,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/mirrors", {
          params: { path: { id: String(project.id) } },
        }),
      ),
    // A running update reports its progress as `project:<id>:mirrors` events;
    // while those are not delivered it is checked every few seconds.
    refetchInterval: (query) =>
      query.state.data?.some(
        (mirror) =>
          mirror.update_status === "scheduled" ||
          mirror.update_status === "started",
      )
        ? poll
        : false,
  });
  const [editing, setEditing] = useState<number>();
  const trail = [{ label: "Settings" }, { label: "Mirroring repositories" }];
  const writable = !project.archived;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={project.full_path} trail={trail} />
      <div className="grid gap-1.5">
        <h1 className="text-2xl font-semibold tracking-tight">
          Mirroring repositories
        </h1>
        <p className="max-w-3xl text-muted">
          Set up your project to automatically push changes to, or pull changes
          from, another repository. Branches, tags and commits are synchronized.
        </p>
      </div>
      {project.access_level < 40 ? (
        <Alert>Only maintainers can see and change repository mirrors.</Alert>
      ) : (
        <>
          {writable && (
            <Panel className="grid gap-4">
              <h2 className="font-semibold">Add new mirror</h2>
              <MirrorEditor
                project={project}
                hasPull={!!mirrors.data?.some((m) => m.direction === "pull")}
                onDone={() => {
                  void client.invalidateQueries({ queryKey: key(project.id) });
                }}
              />
            </Panel>
          )}
          {mirrors.isPending ? (
            <Loading />
          ) : mirrors.isError ? (
            <Retry error={mirrors.error} refetch={mirrors.refetch} />
          ) : (
            <Panel className="p-0 sm:p-0">
              <h2 className="border-b border-line p-4 font-semibold">
                Mirrored repositories{" "}
                <span className="rounded-full bg-zinc-100 px-2 text-xs dark:bg-zinc-800">
                  {mirrors.data.length}
                </span>
              </h2>
              {mirrors.data.length ? (
                <ul aria-label="Mirrors" className="divide-y divide-line">
                  {mirrors.data.map((mirror) => (
                    <li key={mirror.id} className="grid gap-3 p-4">
                      <MirrorRow
                        project={project}
                        mirror={mirror}
                        writable={writable}
                        editing={editing === mirror.id}
                        onEdit={() => {
                          setEditing(
                            editing === mirror.id ? undefined : mirror.id,
                          );
                        }}
                      />
                      {editing === mirror.id && (
                        <div className="rounded-lg border border-line p-4">
                          <MirrorEditor
                            project={project}
                            mirror={mirror}
                            hasPull={false}
                            onDone={() => {
                              setEditing(undefined);
                              void client.invalidateQueries({
                                queryKey: key(project.id),
                              });
                            }}
                          />
                        </div>
                      )}
                    </li>
                  ))}
                </ul>
              ) : (
                <p className="p-4 text-muted">
                  There are currently no mirrored repositories.
                </p>
              )}
            </Panel>
          )}
        </>
      )}
    </div>
  );
}

function Status({ mirror }: { mirror: Mirror }) {
  const status = mirror.update_status;
  const Icon =
    status === "finished"
      ? CircleCheck
      : status === "failed"
        ? CircleAlert
        : status === "started" || status === "scheduled"
          ? LoaderCircle
          : CircleDashed;
  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-xs font-semibold",
        status === "finished" &&
          "bg-emerald-100 text-emerald-800 dark:bg-emerald-400/15 dark:text-emerald-300",
        status === "failed" &&
          "bg-red-100 text-red-800 dark:bg-red-400/15 dark:text-red-300",
        (status === "started" || status === "scheduled") &&
          "bg-blue-100 text-blue-800 dark:bg-blue-400/15 dark:text-blue-300",
        (status === "none" || !(status in STATUS_TEXT)) &&
          "bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300",
      )}
    >
      <Icon
        size={13}
        aria-hidden
        className={cn(status === "started" && "motion-safe:animate-spin")}
      />
      {STATUS_TEXT[status] ?? status}
    </span>
  );
}

function MirrorRow({
  project,
  mirror,
  writable,
  editing,
  onEdit,
}: {
  project: Project;
  mirror: Mirror;
  writable: boolean;
  editing: boolean;
  onEdit: () => void;
}) {
  const client = useQueryClient();
  const [syncing, setSyncing] = useState(false);
  const Direction =
    mirror.direction === "push" ? ArrowUpFromLine : ArrowDownToLine;
  const params = {
    path: { id: String(project.id), mirror_id: mirror.id },
  };
  return (
    <div className="grid gap-2">
      <div className="flex flex-wrap items-center gap-2">
        <span className="inline-flex items-center gap-1.5 rounded-md border border-line px-2 py-0.5 text-xs font-medium">
          <Direction size={13} aria-hidden />
          {mirror.direction === "push" ? "Push" : "Pull"}
        </span>
        <code className="min-w-0 flex-1 font-mono text-sm wrap-anywhere">
          {mirror.url}
        </code>
        <Status mirror={mirror} />
        {!mirror.enabled && (
          <span className="rounded-full border border-line px-2 py-0.5 text-xs">
            Disabled
          </span>
        )}
      </div>
      <dl className="grid gap-x-6 gap-y-1 text-sm sm:grid-cols-3">
        <div>
          <dt className="text-xs text-muted">Last successful update</dt>
          <dd>
            {mirror.last_successful_update_at ? (
              <TimeAgo value={mirror.last_successful_update_at} />
            ) : (
              "Never"
            )}
          </dd>
        </div>
        <div>
          <dt className="text-xs text-muted">Last attempt</dt>
          <dd>
            {mirror.last_update_at ? (
              <TimeAgo value={mirror.last_update_at} />
            ) : (
              "None yet"
            )}
          </dd>
        </div>
        <div>
          <dt className="text-xs text-muted">Authentication</dt>
          <dd>
            {mirror.auth_method === "password"
              ? mirror.credentials_set
                ? "Username and password (stored)"
                : "Username and password (missing)"
              : "None"}
          </dd>
        </div>
      </dl>
      {mirror.last_error && (
        <p
          role="status"
          className="flex items-start gap-2 rounded-lg border border-red-500/30 bg-red-500/5 p-2.5 text-sm text-red-800 dark:text-red-200"
        >
          <CircleAlert size={15} className="mt-0.5 shrink-0" aria-hidden />
          <span>
            <span className="font-medium">Error: </span>
            {mirror.last_error}
          </span>
        </p>
      )}
      {writable && (
        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            className="h-8"
            disabled={syncing || !mirror.enabled}
            title={
              mirror.enabled ? undefined : "Enable the mirror to update it."
            }
            onClick={() => {
              setSyncing(true);
              complete(
                api.POST("/api/v1/projects/{id}/mirrors/{mirror_id}/sync", {
                  params,
                }),
              )
                .then(async () => {
                  toast.success(
                    "Update scheduled. The status refreshes on its own.",
                  );
                  await client.invalidateQueries({ queryKey: key(project.id) });
                })
                .catch((failure: unknown) => {
                  if (failure instanceof ApiFailure && failure.status === 429)
                    toast.error(rateLimited(failure));
                  else if (
                    failure instanceof ApiFailure &&
                    failure.status === 409
                  )
                    toast.error("The mirror is disabled or already updating.");
                  else toast.error(failureText(failure));
                })
                .finally(() => {
                  setSyncing(false);
                });
            }}
          >
            <RefreshCw className={cn(syncing && "motion-safe:animate-spin")} />
            Update now
          </Button>
          <Button
            variant="outline"
            className="h-8"
            aria-expanded={editing}
            onClick={onEdit}
          >
            <Pencil />
            {editing ? "Close editor" : "Edit"}
          </Button>
          <Confirm
            trigger={
              <Button
                variant="outline"
                className="h-8 text-red-700 dark:text-red-300"
              >
                <Trash2 />
                Remove
              </Button>
            }
            title="Remove mirror?"
            description={
              "The " +
              mirror.direction +
              " mirror " +
              mirror.url +
              " and its stored credentials are removed."
            }
            confirm="Remove mirror"
            onConfirm={async () => {
              await complete(
                api.DELETE("/api/v1/projects/{id}/mirrors/{mirror_id}", {
                  params,
                }),
              );
              await client.invalidateQueries({ queryKey: key(project.id) });
              toast.success("Mirror removed.");
            }}
          />
        </div>
      )}
    </div>
  );
}

/** Add (no `mirror`) or edit a mirror. Credentials are write-only. */
export function MirrorEditor({
  project,
  mirror,
  hasPull,
  onDone,
}: {
  project: Project;
  mirror?: Mirror;
  hasPull: boolean;
  onDone: () => void;
}) {
  const id = useId();
  const hydrated = useHydrated();
  const [form, setForm] = useState<MirrorForm>(
    mirror ? formOf(mirror) : emptyForm(),
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const set = (change: Partial<MirrorForm>) => {
    setForm((current) => ({ ...current, ...change }));
  };
  // A project has at most one pull mirror: new mirrors then push.
  const direction = !mirror && hasPull ? "push" : form.direction;
  const pull = direction === "pull";
  return (
    <form
      method="post"
      aria-label={mirror ? "Edit mirror" : "Add new mirror"}
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        if (busy) return;
        const result = mirrorBody({ ...form, direction }, mirror);
        if ("problem" in result) {
          setError(result.problem);
          return;
        }
        setBusy(true);
        setError("");
        const path = { id: String(project.id) };
        ("update" in result && mirror
          ? read(
              api.PATCH("/api/v1/projects/{id}/mirrors/{mirror_id}", {
                params: { path: { ...path, mirror_id: mirror.id } },
                body: result.update,
              }),
            )
          : "create" in result
            ? read(
                api.POST("/api/v1/projects/{id}/mirrors", {
                  params: { path },
                  body: result.create,
                }),
              )
            : Promise.reject(new Error("unreachable"))
        )
          .then(() => {
            toast.success(mirror ? "Mirror saved." : "Mirror added.");
            setForm(
              mirror ? { ...form, username: "", password: "" } : emptyForm(),
            );
            onDone();
          })
          .catch((failure: unknown) => {
            setError(
              failure instanceof ApiFailure && failure.status === 409 && !mirror
                ? "This project already has a pull mirror."
                : failure instanceof ApiFailure && failure.status === 422
                  ? "A project can have at most ten push mirrors."
                  : failureText(failure),
            );
          })
          .finally(() => {
            setBusy(false);
          });
      }}
    >
      <fieldset disabled={busy} className="grid min-w-0 gap-4">
        <div className="grid gap-1.5">
          <label className="grid gap-1.5">
            <span className="font-medium">Git repository URL</span>
            <Input
              type="url"
              value={form.url}
              required
              maxLength={2048}
              className="font-mono"
              spellCheck={false}
              placeholder="https://example.com/group/project.git"
              aria-describedby={id + "-url"}
              onChange={(event) => {
                set({ url: event.target.value });
              }}
            />
          </label>
          <span id={id + "-url"} className="text-xs text-muted">
            The repository must be reachable over HTTPS. Don’t put credentials
            in the URL.
          </span>
        </div>
        <div className="grid items-start gap-4 sm:grid-cols-2">
          <label className="grid gap-1.5">
            <span className="font-medium">Mirror direction</span>
            <Select
              value={direction}
              disabled={!!mirror}
              onChange={(event) => {
                set({
                  direction: event.target.value === "push" ? "push" : "pull",
                });
              }}
            >
              <option value="pull" disabled={hasPull && !mirror}>
                Pull
                {hasPull && !mirror ? " (this project already has one)" : ""}
              </option>
              <option value="push">Push</option>
            </Select>
          </label>
          <label className="grid gap-1.5">
            <span className="font-medium">Authentication method</span>
            <Select
              value={form.auth_method}
              onChange={(event) => {
                set({
                  auth_method:
                    event.target.value === "password" ? "password" : "none",
                });
              }}
            >
              <option value="none">None</option>
              <option value="password">Username and password</option>
            </Select>
          </label>
        </div>
        {form.auth_method === "password" && (
          <div className="grid items-start gap-4 sm:grid-cols-2">
            <label className="grid gap-1.5">
              <span className="font-medium">Username</span>
              <Input
                value={form.username}
                autoComplete="off"
                spellCheck={false}
                maxLength={255}
                placeholder={
                  mirror?.credentials_set ? "Stored (not shown)" : undefined
                }
                onChange={(event) => {
                  set({ username: event.target.value });
                }}
              />
            </label>
            <div className="grid gap-1.5">
              <label className="grid gap-1.5">
                <span className="font-medium">Password or access token</span>
                <Input
                  type="password"
                  value={form.password}
                  autoComplete="new-password"
                  maxLength={1024}
                  placeholder={
                    mirror?.credentials_set ? "Stored (not shown)" : undefined
                  }
                  aria-describedby={id + "-password"}
                  onChange={(event) => {
                    set({ password: event.target.value });
                  }}
                />
              </label>
              <span id={id + "-password"} className="text-xs text-muted">
                {mirror?.credentials_set
                  ? "Leave empty to keep the stored credentials. They are never shown again."
                  : "Stored encrypted and never shown again."}
              </span>
            </div>
          </div>
        )}
        <fieldset className="grid gap-2">
          <legend className="mb-1 font-medium">Options</legend>
          <Check
            label="Mirror only protected branches"
            hint="Only refs that match protected branch and tag rules are mirrored."
            checked={form.only_protected_branches}
            onChange={(value) => {
              set({ only_protected_branches: value });
            }}
          />
          {pull ? (
            <>
              <Check
                label="Overwrite diverged branches"
                hint="Diverged local branches are replaced by the remote ones; branches deleted upstream are deleted (never the default branch)."
                checked={form.mirror_overwrites_diverged_branches}
                onChange={(value) => {
                  set({ mirror_overwrites_diverged_branches: value });
                }}
              />
              <Check
                label="Trigger pipelines for mirror updates"
                checked={form.mirror_trigger_builds}
                onChange={(value) => {
                  set({ mirror_trigger_builds: value });
                }}
              />
            </>
          ) : (
            <Check
              label="Keep divergent refs"
              hint="Refs that changed on the remote are left alone instead of being overwritten."
              checked={form.keep_divergent_refs}
              onChange={(value) => {
                set({ keep_divergent_refs: value });
              }}
            />
          )}
          <Check
            label="Enabled"
            checked={form.enabled}
            onChange={(value) => {
              set({ enabled: value });
            }}
          />
        </fieldset>
        <label className="grid gap-1.5 sm:max-w-xs">
          <span className="font-medium">Update interval (minutes)</span>
          <Input
            type="number"
            min={5}
            max={1440}
            step={1}
            value={form.interval_minutes}
            onChange={(event) => {
              set({ interval_minutes: Number(event.target.value) });
            }}
          />
        </label>
        {error && <Alert>{error}</Alert>}
        <Button
          type="submit"
          className="justify-self-start"
          disabled={busy || !hydrated}
        >
          <FolderSync />
          {busy ? "Saving…" : mirror ? "Save changes" : "Mirror repository"}
        </Button>
      </fieldset>
    </form>
  );
}

function Check({
  label,
  hint,
  checked,
  onChange,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  onChange: (value: boolean) => void;
}) {
  return (
    <label className="flex items-start gap-2.5">
      <input
        type="checkbox"
        className="mt-1 size-4 accent-indigo-600"
        checked={checked}
        onChange={(event) => {
          onChange(event.target.checked);
        }}
      />
      <span className="grid">
        <span>{label}</span>
        {hint && <span className="text-sm text-muted">{hint}</span>}
      </span>
    </label>
  );
}
