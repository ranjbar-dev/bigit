"use client";
import { useId, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { z } from "zod";
import { CircleCheck, CircleSlash, CircleX } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import { api, read, type Models } from "@/lib/api/client";
import { describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { TimeAgo } from "@/features/issues/components";
import { useFormat } from "@/features/shared/format";
import { aiKeys } from "./api";
import { Check } from "./settings";
import { backendLabel, formatCost, kindLabel, type AiSettings } from "./model";

const BACKENDS = ["claude", "codex"] as const;

const optionalLimit = z
  .string()
  .trim()
  .refine(
    (v) => v === "" || (/^\d+$/.test(v) && Number(v) >= 1),
    "Daily limits must be whole numbers of at least 1, or empty for no limit.",
  )
  .transform((v) => (v === "" ? null : Number(v)));
const range = (name: string, min: number, max: number) =>
  z
    .string()
    .trim()
    .refine(
      (v) => /^\d+$/.test(v) && Number(v) >= min && Number(v) <= max,
      name +
        " must be a whole number from " +
        String(min) +
        " to " +
        String(max) +
        ".",
    )
    .transform(Number);

const schema = z.object({
  enabled: z.boolean(),
  paused: z.boolean(),
  backends: z.array(z.enum(BACKENDS)).min(1, "Choose at least one backend."),
  default_backend: z.enum(BACKENDS),
  runner_tag: z
    .string()
    .trim()
    .max(255)
    .transform((v) => (v === "" ? null : v)),
  project_daily_limit: optionalLimit,
  user_daily_limit: optionalLimit,
  instance_daily_limit: optionalLimit,
  project_concurrency: range("Concurrent tasks per project", 1, 20),
  timeout_minutes: range("The timeout", 5, 180),
  max_turns: range("Turns", 1, 200),
  chat_max_turns: range("Turns per chat message", 1, 500),
});

type Form = z.input<typeof schema>;
const text = (n: number | null | undefined) => (n == null ? "" : String(n));
const toForm = (s: AiSettings): Form => ({
  enabled: s.enabled,
  paused: s.paused,
  backends: s.backends.filter((b): b is (typeof BACKENDS)[number] =>
    (BACKENDS as readonly string[]).includes(b),
  ),
  default_backend: (BACKENDS as readonly string[]).includes(s.default_backend)
    ? (s.default_backend as (typeof BACKENDS)[number])
    : "claude",
  runner_tag: s.runner_tag ?? "",
  project_daily_limit: text(s.project_daily_limit),
  user_daily_limit: text(s.user_daily_limit),
  instance_daily_limit: text(s.instance_daily_limit),
  project_concurrency: String(s.project_concurrency),
  timeout_minutes: String(s.timeout_minutes),
  max_turns: String(s.max_turns),
  chat_max_turns: String(s.chat_max_turns),
});

/** `/-/admin/ai`: instance AI settings, agent runners and usage (sudo mode). */
export function AdminAi() {
  const settings = useQuery({
    queryKey: [...aiKeys.admin, "settings"],
    queryFn: () => read(api.GET("/api/v1/admin/ai/settings")),
  });
  return (
    <div className="grid min-w-0 gap-6">
      {settings.isPending ? (
        <Loading />
      ) : settings.isError ? (
        <Retry error={settings.error} refetch={settings.refetch} />
      ) : (
        <AdminForm
          key={JSON.stringify(settings.data)}
          settings={settings.data}
        />
      )}
      <Usage />
    </div>
  );
}

function Field({
  label,
  hint,
  children,
}: {
  label: string;
  hint?: string;
  children: (id: string, hintId?: string) => React.ReactNode;
}) {
  const id = useId();
  return (
    <div className="grid gap-1.5">
      <label htmlFor={id} className="font-medium">
        {label}
      </label>
      {children(id, hint ? id + "-hint" : undefined)}
      {hint && (
        <p id={id + "-hint"} className="text-xs text-muted">
          {hint}
        </p>
      )}
    </div>
  );
}

function AdminForm({ settings }: { settings: AiSettings }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const [value, setValue] = useState(() => toForm(settings));
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const dirty = JSON.stringify(value) !== JSON.stringify(toForm(settings));
  function set<K extends keyof Form>(key: K, next: Form[K]) {
    setValue((current) => ({ ...current, [key]: next }));
  }
  async function save() {
    setError("");
    const parsed = schema
      .refine((v) => v.backends.includes(v.default_backend), {
        error: "The default backend must be one of the offered backends.",
      })
      .safeParse(value);
    if (!parsed.success) {
      setError(parsed.error.issues[0]?.message ?? "Check your entries.");
      return;
    }
    setSaving(true);
    try {
      const updated = await read(
        api.PUT("/api/v1/admin/ai/settings", { body: parsed.data }),
      );
      client.setQueryData([...aiKeys.admin, "settings"], updated);
      void client.invalidateQueries({ queryKey: ["ai"] });
      toast.success("AI settings saved.");
    } catch (failure) {
      toast.error(describeFailure(failure));
    } finally {
      setSaving(false);
    }
  }
  return (
    <form
      method="post"
      aria-label="Instance AI settings"
      className="grid max-w-3xl gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        if (dirty && !saving) void save();
      }}
    >
      <fieldset disabled={saving} className="grid gap-5">
        <Panel className="grid gap-4">
          <h2 className="font-semibold">AI assist</h2>
          <Check
            label="Enable AI assist on this instance"
            hint="Projects must also enable it in Settings → AI."
            checked={value.enabled}
            onChange={(next) => {
              set("enabled", next);
            }}
          />
          <Check
            label="Pause all new AI tasks"
            hint="Running tasks finish; new requests are refused until you resume."
            checked={value.paused}
            onChange={(next) => {
              set("paused", next);
            }}
          />
        </Panel>
        <Panel className="grid gap-4">
          <h2 className="font-semibold">Backends and runners</h2>
          <fieldset className="grid gap-2">
            <legend className="mb-1 font-medium">Offered backends</legend>
            {BACKENDS.map((backend) => (
              <Check
                key={backend}
                label={backendLabel(backend)}
                checked={value.backends.includes(backend)}
                onChange={(next) => {
                  set(
                    "backends",
                    next
                      ? [...value.backends, backend]
                      : value.backends.filter((b) => b !== backend),
                  );
                }}
              />
            ))}
          </fieldset>
          <Field label="Default backend">
            {(id) => (
              <Select
                id={id}
                className="sm:w-72"
                value={value.default_backend}
                onChange={(event) => {
                  set(
                    "default_backend",
                    event.target.value === "codex" ? "codex" : "claude",
                  );
                }}
              >
                {BACKENDS.map((backend) => (
                  <option key={backend} value={backend}>
                    {backendLabel(backend)}
                  </option>
                ))}
              </Select>
            )}
          </Field>
          <Field
            label="Agent runner tag"
            hint="AI jobs run only on agent runners with this tag. Leave empty to use any agent runner that runs untagged jobs."
          >
            {(id, hint) => (
              <Input
                id={id}
                aria-describedby={hint}
                className="font-mono sm:w-72"
                spellCheck={false}
                maxLength={255}
                value={value.runner_tag}
                onChange={(event) => {
                  set("runner_tag", event.target.value);
                }}
              />
            )}
          </Field>
        </Panel>
        <Panel className="grid gap-4">
          <h2 className="font-semibold">Quotas and limits</h2>
          <div className="grid gap-4 sm:grid-cols-3">
            {(
              [
                ["instance_daily_limit", "Tasks per day on the instance"],
                ["project_daily_limit", "Tasks per project per day"],
                ["user_daily_limit", "Tasks per person per day"],
              ] as const
            ).map(([key, label]) => (
              <Field key={key} label={label} hint="Empty: no limit.">
                {(id, hint) => (
                  <Input
                    id={id}
                    aria-describedby={hint}
                    inputMode="numeric"
                    value={value[key]}
                    onChange={(event) => {
                      set(key, event.target.value);
                    }}
                  />
                )}
              </Field>
            ))}
          </div>
          <div className="grid gap-4 sm:grid-cols-3">
            {(
              [
                [
                  "project_concurrency",
                  "Queued or running per project",
                  "1 to 20.",
                ],
                [
                  "timeout_minutes",
                  "Time limit per task (minutes)",
                  "5 to 180.",
                ],
                ["max_turns", "Agent turns per task", "1 to 200."],
                ["chat_max_turns", "Agent turns per chat message", "1 to 500."],
              ] as const
            ).map(([key, label, hint]) => (
              <Field key={key} label={label} hint={hint}>
                {(id, hintId) => (
                  <Input
                    id={id}
                    aria-describedby={hintId}
                    inputMode="numeric"
                    required
                    value={value[key]}
                    onChange={(event) => {
                      set(key, event.target.value);
                    }}
                  />
                )}
              </Field>
            ))}
          </div>
        </Panel>
        {error && (
          <p role="alert" className="text-sm text-red-700 dark:text-red-300">
            {error}
          </p>
        )}
        <div>
          <Button type="submit" disabled={!hydrated || !dirty || saving}>
            {saving ? "Saving…" : "Save changes"}
          </Button>
        </div>
      </fieldset>
    </form>
  );
}

const DAYS = [1, 7, 30, 90] as const;

function Usage() {
  const [days, setDays] = useState<number>(7);
  const format = useFormat();
  const usage = useQuery({
    queryKey: [...aiKeys.admin, "usage", days],
    queryFn: () =>
      read(api.GET("/api/v1/admin/ai/usage", { params: { query: { days } } })),
  });
  const totals = useMemo(() => {
    const rows = usage.data?.rows ?? [];
    return rows.reduce(
      (sum, row) => ({
        tasks: sum.tasks + row.tasks,
        succeeded: sum.succeeded + row.succeeded,
        failed: sum.failed + row.failed,
        cost: sum.cost + (row.cost_usd ?? 0),
        costKnown: sum.costKnown || row.cost_usd != null,
      }),
      { tasks: 0, succeeded: 0, failed: 0, cost: 0, costKnown: false },
    );
  }, [usage.data]);
  return (
    <section aria-labelledby="ai-usage" className="grid gap-4">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <h2 id="ai-usage" className="text-lg font-semibold">
          Agent runners and usage
        </h2>
        <label className="flex items-center gap-2 text-sm">
          <span className="font-medium">Period</span>
          <Select
            className="h-9 w-40"
            value={days}
            onChange={(event) => {
              setDays(Number(event.target.value));
            }}
          >
            {DAYS.map((n) => (
              <option key={n} value={n}>
                {n === 1 ? "Last 24 hours" : "Last " + String(n) + " days"}
              </option>
            ))}
          </Select>
        </label>
      </div>
      {usage.isPending ? (
        <Loading />
      ) : usage.isError ? (
        <Retry error={usage.error} refetch={usage.refetch} />
      ) : (
        <>
          <Runners runners={usage.data.runners} />
          <Panel className="grid gap-3 p-0 sm:p-0">
            <p className="flex flex-wrap gap-x-6 gap-y-1 border-b border-line p-4 text-sm">
              <span>
                <strong>{format.number(totals.tasks)}</strong> tasks
              </span>
              <span>
                <strong>{format.number(totals.succeeded)}</strong> succeeded
              </span>
              <span>
                <strong>{format.number(totals.failed)}</strong> failed
              </span>
              {totals.costKnown && (
                <span>
                  <strong>{formatCost(totals.cost)}</strong> reported cost
                </span>
              )}
            </p>
            {usage.data.rows.length === 0 ? (
              <p className="p-4 pt-0 text-muted">No AI tasks in this period.</p>
            ) : (
              <div
                className="overflow-x-auto"
                role="region"
                aria-label="AI usage"
                tabIndex={0}
              >
                <table className="w-full min-w-[44rem] text-left text-sm">
                  <caption className="sr-only">
                    AI tasks per day, project, user and kind
                  </caption>
                  <thead className="text-xs text-muted">
                    <tr className="border-b border-line">
                      {[
                        "Day",
                        "Project",
                        "User",
                        "Kind",
                        "Tasks",
                        "Succeeded",
                        "Failed",
                        "Tokens",
                        "Cost",
                      ].map((head) => (
                        <th
                          key={head}
                          scope="col"
                          className="px-4 py-2 font-semibold"
                        >
                          {head}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-line">
                    {usage.data.rows.map((row) => (
                      <tr
                        key={[
                          row.day,
                          row.project_id,
                          row.user_id,
                          row.kind,
                        ].join(":")}
                      >
                        <td className="px-4 py-2 whitespace-nowrap">
                          {row.day}
                        </td>
                        <td className="px-4 py-2 whitespace-nowrap">
                          {row.project_path}
                        </td>
                        <td className="px-4 py-2 whitespace-nowrap">
                          @{row.username}
                        </td>
                        <td className="px-4 py-2">{kindLabel(row.kind)}</td>
                        <td className="px-4 py-2">
                          {format.number(row.tasks)}
                        </td>
                        <td className="px-4 py-2">
                          {format.number(row.succeeded)}
                        </td>
                        <td className="px-4 py-2">
                          {format.number(row.failed)}
                        </td>
                        <td className="px-4 py-2 whitespace-nowrap">
                          {row.tokens_in == null && row.tokens_out == null
                            ? "—"
                            : format.number(row.tokens_in ?? 0) +
                              " / " +
                              format.number(row.tokens_out ?? 0)}
                        </td>
                        <td className="px-4 py-2">
                          {formatCost(row.cost_usd) || "—"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </Panel>
        </>
      )}
    </section>
  );
}

function Runners({ runners }: { runners: Models["AiRunner"][] }) {
  return (
    <Panel className="grid gap-3">
      <h3 className="font-semibold">Agent runners</h3>
      {runners.length === 0 ? (
        <p className="text-muted">
          No runner offers the agent executor. Register one with{" "}
          <code className="font-mono">--executor agent</code> and the runner tag
          above; see the AI assist guide.
        </p>
      ) : (
        <ul className="divide-y divide-line">
          {runners.map((runner) => {
            const state = runner.paused
              ? {
                  label: "Paused",
                  icon: CircleSlash,
                  tone: "text-zinc-600 dark:text-zinc-400",
                }
              : runner.online
                ? {
                    label: "Online",
                    icon: CircleCheck,
                    tone: "text-emerald-700 dark:text-emerald-400",
                  }
                : {
                    label: "Offline",
                    icon: CircleX,
                    tone: "text-red-700 dark:text-red-400",
                  };
            const Icon = state.icon;
            return (
              <li
                key={runner.id}
                className="flex flex-wrap items-center gap-x-4 gap-y-1 py-2"
              >
                <span
                  className={
                    "flex items-center gap-1.5 font-semibold " + state.tone
                  }
                >
                  <Icon size={15} aria-hidden />
                  {state.label}
                </span>
                <span className="min-w-0 flex-1 wrap-anywhere">
                  #{runner.id} {runner.description || "no description"}
                </span>
                <span className="flex flex-wrap gap-1">
                  {runner.tags.map((tag) => (
                    <span
                      key={tag}
                      className="rounded-full border border-line px-1.5 text-xs"
                    >
                      {tag}
                    </span>
                  ))}
                </span>
                <span className="text-xs text-muted">
                  {runner.contacted_at ? (
                    <TimeAgo value={runner.contacted_at} prefix="contacted " />
                  ) : (
                    "never contacted"
                  )}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </Panel>
  );
}
