"use client";
import { useId, useState, type ReactNode } from "react";
import Link from "next/link";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { api, ApiFailure, read } from "@/lib/api/client";
import { describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { Breadcrumbs } from "@/features/issues/components";
import type { Project } from "@/features/issues/model";
import { aiKeys, useAiSettings } from "./api";
import { AiChip } from "./components";
import {
  AI_KINDS,
  backendLabel,
  canConfigureAi,
  kindLabel,
  tasksLink,
  type ProjectAiSettings,
} from "./model";

export function Check({
  label,
  hint,
  checked,
  onChange,
}: {
  label: ReactNode;
  hint?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <div className="grid gap-0.5">
      <label className="flex items-start gap-2.5 font-medium">
        <input
          type="checkbox"
          checked={checked}
          aria-describedby={hint ? id : undefined}
          onChange={(event) => {
            onChange(event.target.checked);
          }}
          className="mt-1 size-4 accent-indigo-600"
        />
        {label}
      </label>
      {hint && (
        <p id={id} className="pl-6.5 text-sm text-muted">
          {hint}
        </p>
      )}
    </div>
  );
}

const limit = z
  .string()
  .trim()
  .refine(
    (v) =>
      v === "" || (/^\d+$/.test(v) && Number(v) >= 1 && Number(v) <= 10000),
    "Daily limits must be whole numbers from 1 to 10000, or empty.",
  )
  .transform((v) => (v === "" ? 0 : Number(v)));

type Form = {
  enabled: boolean;
  auto_review: boolean;
  backend: string;
  kinds: string[];
  daily_limit: string;
  user_daily_limit: string;
  site_url: string;
  /** One name per line. */
  deploy_jobs: string;
  deploy_default: boolean;
};

const toForm = (s: ProjectAiSettings): Form => ({
  enabled: s.enabled,
  auto_review: s.auto_review,
  backend: s.backend ?? "",
  kinds: s.kinds,
  daily_limit: s.daily_limit == null ? "" : String(s.daily_limit),
  user_daily_limit:
    s.user_daily_limit == null ? "" : String(s.user_daily_limit),
  site_url: s.site_url ?? "",
  deploy_jobs: s.deploy_jobs.join("\n"),
  deploy_default: s.deploy_default,
});

const jobNames = (text: string) =>
  text
    .split("\n")
    .map((name) => name.trim())
    .filter(Boolean);

/** `/<project>/-/settings/ai` (Settings → AI). */
export function ProjectAiSettingsPage({ project }: { project: Project }) {
  const settings = useAiSettings(project);
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={project.full_path}
        trail={[{ label: "Settings" }, { label: "AI" }]}
      />
      <div className="grid gap-1.5">
        <h1 className="flex items-center gap-2 text-2xl font-semibold tracking-tight">
          AI assist <AiChip />
        </h1>
        <p className="max-w-3xl text-muted">
          Let <code>@bigit-bot</code> review merge requests, answer questions,
          draft fixes and write descriptions in this project. Tasks run as jobs
          on the instance’s agent runners, see only what the person who started
          them can see, and never receive CI/CD variables.
        </p>
      </div>
      {settings.isPending ? (
        <Loading />
      ) : settings.isError ? (
        <Retry error={settings.error} refetch={settings.refetch} />
      ) : (
        <SettingsForm
          key={JSON.stringify(settings.data)}
          project={project}
          settings={settings.data}
        />
      )}
    </div>
  );
}

function SettingsForm({
  project,
  settings,
}: {
  project: Project;
  settings: ProjectAiSettings;
}) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const ids = useId();
  const [value, setValue] = useState(() => toForm(settings));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const allowed = canConfigureAi(project);
  const saved = toForm(settings);
  const dirty = JSON.stringify(saved) !== JSON.stringify(value);
  const explanation = project.archived
    ? "This project is archived and read-only."
    : !allowed
      ? "Only project Maintainers and Owners can change the AI settings."
      : undefined;
  const instanceOff = settings.enabled && !settings.available;
  function set<K extends keyof Form>(key: K, next: Form[K]) {
    setValue((current) => ({ ...current, [key]: next }));
  }
  async function save() {
    setError("");
    const parsed = z
      .object({
        daily_limit: limit,
        user_daily_limit: limit,
        site_url: z
          .string()
          .trim()
          .refine(
            (v) => v === "" || (/^https?:\/\//i.test(v) && URL.canParse(v)),
            "The site address must start with https://.",
          ),
        deploy_jobs: z
          .string()
          .transform(jobNames)
          .refine((v) => v.length <= 10, "Name at most 10 deploy jobs."),
      })
      .safeParse(value);
    if (!parsed.success) {
      setError(parsed.error.issues[0]?.message ?? "Check your entries.");
      return;
    }
    setSaving(true);
    try {
      const updated = await read(
        api.PUT("/api/v1/projects/{id}/ai/settings", {
          params: { path: { id: String(project.id) } },
          body: {
            enabled: value.enabled,
            auto_review: value.auto_review,
            backend: value.backend,
            kinds: AI_KINDS.filter((kind) => value.kinds.includes(kind)),
            daily_limit: parsed.data.daily_limit,
            user_daily_limit: parsed.data.user_daily_limit,
            site_url: parsed.data.site_url,
            deploy_jobs: parsed.data.deploy_jobs,
            deploy_default: value.deploy_default,
          },
        }),
      );
      client.setQueryData(aiKeys.settings(project.id), updated);
      toast.success("AI settings saved.");
    } catch (failure) {
      if (
        failure instanceof ApiFailure &&
        failure.status === 400 &&
        parsed.data.site_url !== saved.site_url
      )
        setError(
          "BGit can’t show this site address. Use a public https:// address that isn’t BGit’s own; an administrator can allow others in Admin → Settings → Outbound requests.",
        );
      else toast.error(describeFailure(failure));
    } finally {
      setSaving(false);
    }
  }
  return (
    <form
      method="post"
      aria-label="AI settings"
      className="grid max-w-3xl gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        if (allowed && dirty && !saving) void save();
      }}
    >
      {explanation && (
        <p role="note" className="rounded-lg border border-line p-3 text-sm">
          {explanation}
        </p>
      )}
      {instanceOff && (
        <p
          role="status"
          className="rounded-lg border border-amber-600/30 bg-amber-50 p-3 text-sm text-amber-900 dark:bg-amber-400/10 dark:text-amber-100"
        >
          AI assist is turned off or paused on this instance. Your settings are
          kept and apply when an administrator turns it on again.
        </p>
      )}
      <fieldset disabled={!allowed || saving} className="grid gap-5">
        <Panel className="grid gap-4">
          <Check
            label="Enable AI assist in this project"
            hint="Developers and above can start AI tasks and mention @bigit-bot. Reporters see results but can’t start tasks."
            checked={value.enabled}
            onChange={(next) => {
              set("enabled", next);
            }}
          />
          <Check
            label="Review merge requests automatically"
            hint="When a Developer or above opens a merge request or marks it as ready, @bigit-bot reviews it."
            checked={value.auto_review}
            onChange={(next) => {
              set("auto_review", next);
            }}
          />
        </Panel>
        <Panel className="grid gap-3">
          <fieldset className="grid gap-3">
            <legend className="mb-1 font-semibold">Allowed tasks</legend>
            <p className="text-sm text-muted">
              Only the kinds selected here can be started in this project.
            </p>
            <div className="grid gap-2 sm:grid-cols-2">
              {AI_KINDS.map((kind) => (
                <Check
                  key={kind}
                  label={kindLabel(kind)}
                  checked={value.kinds.includes(kind)}
                  onChange={(next) => {
                    set(
                      "kinds",
                      next
                        ? [...value.kinds, kind]
                        : value.kinds.filter((item) => item !== kind),
                    );
                  }}
                />
              ))}
            </div>
          </fieldset>
        </Panel>
        <Panel className="grid gap-4">
          {settings.backends.length > 1 && (
            <label className="grid gap-1.5">
              <span className="font-medium">Backend</span>
              <Select
                value={value.backend}
                onChange={(event) => {
                  set("backend", event.target.value);
                }}
                className="sm:w-72"
              >
                <option value="">
                  Instance default ({backendLabel(settings.effective_backend)})
                </option>
                {settings.backends.map((backend) => (
                  <option key={backend} value={backend}>
                    {backendLabel(backend)}
                  </option>
                ))}
              </Select>
              <span className="text-sm text-muted">
                The command-line agent that runs this project’s tasks. People
                can still pick another offered backend for a single review.
              </span>
            </label>
          )}
          <div className="grid gap-4 sm:grid-cols-2">
            <LimitField
              label="Tasks per day for this project"
              value={value.daily_limit}
              onChange={(next) => {
                set("daily_limit", next);
              }}
            />
            <LimitField
              label="Tasks per person per day"
              value={value.user_daily_limit}
              onChange={(next) => {
                set("user_daily_limit", next);
              }}
            />
          </div>
        </Panel>
        <Panel className="grid gap-4">
          <h2 className="font-semibold">Site and deployment</h2>
          <div className="grid gap-1.5">
            <label htmlFor={ids + "-site"} className="font-medium">
              Site address
            </label>
            <Input
              id={ids + "-site"}
              type="url"
              inputMode="url"
              value={value.site_url}
              placeholder="https://www.example.com"
              aria-describedby={ids + "-site-hint"}
              onChange={(event) => {
                set("site_url", event.target.value);
              }}
            />
            <p id={ids + "-site-hint"} className="text-sm text-muted">
              The AI chat opens this site next to the conversation, so people
              can use it and point at what should change. It is the real site:
              forms sent there are real, and what people type there passes
              through BGit.
              {!settings.preview_available &&
                " This instance has no preview host yet; an administrator has to set one up."}
            </p>
          </div>
          <Check
            label="Deploy by default"
            hint="New chats start with “Commit and deploy”. Everyone can change it for each message."
            checked={value.deploy_default}
            onChange={(next) => {
              set("deploy_default", next);
            }}
          />
          <div className="grid gap-1.5">
            <label htmlFor={ids + "-jobs"} className="font-medium">
              Deploy jobs
            </label>
            <textarea
              id={ids + "-jobs"}
              rows={2}
              value={value.deploy_jobs}
              placeholder="deploy"
              aria-describedby={ids + "-jobs-hint"}
              className="field-sizing-content min-h-16 w-full rounded-lg border border-line bg-panel px-3 py-2 font-mono text-sm sm:w-72"
              onChange={(event) => {
                set("deploy_jobs", event.target.value);
              }}
            />
            <p id={ids + "-jobs-hint"} className="text-sm text-muted">
              Names of the pipeline jobs that deploy, one per line. Leave it
              empty to use every job with an <code>environment</code>.
            </p>
          </div>
        </Panel>
        {error && (
          <p role="alert" className="text-sm text-red-700 dark:text-red-300">
            {error}
          </p>
        )}
        <div className="flex flex-wrap items-center gap-3">
          <Button type="submit" disabled={!hydrated || !dirty || saving}>
            {saving ? "Saving…" : "Save changes"}
          </Button>
          <Link
            href={tasksLink(project)}
            className="text-sm font-medium text-accent hover:underline"
          >
            View AI tasks
          </Link>
        </div>
      </fieldset>
    </form>
  );
}

function LimitField({
  label,
  value,
  onChange,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
}) {
  const id = useId();
  return (
    <div className="grid gap-1.5">
      <label htmlFor={id} className="font-medium">
        {label}
      </label>
      <Input
        id={id}
        inputMode="numeric"
        value={value}
        placeholder="Instance limit"
        aria-describedby={id + "-hint"}
        onChange={(event) => {
          onChange(event.target.value);
        }}
      />
      <p id={id + "-hint"} className="text-xs text-muted">
        Leave empty to use the instance limit.
      </p>
    </div>
  );
}
