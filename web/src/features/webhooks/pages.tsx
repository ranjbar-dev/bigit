"use client";
import { NotFound } from "@/features/issues/components";
import { Suspense, useState } from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import {
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { ChevronDown, Pencil, Plus, Send, Trash2, Webhook } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Alert,
  describeFailure,
  Panel,
  Retry,
  Section,
} from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { useFormat } from "@/features/shared/format";
import { useLiveFallback } from "@/features/shared/events";
import { LoadMore } from "@/features/shared/pages";
import { Breadcrumbs, TimeAgo } from "@/features/issues/components";
import type { Group, Project } from "@/features/issues/model";
import { ApiFailure } from "@/lib/api/client";
import { Badge } from "@/features/registry/badges";
import {
  CodeBlock,
  ConfirmDialog,
  Fact,
  toastFailure,
} from "@/features/registry/ui";
import {
  createHook,
  DELIVERIES_PER_PAGE,
  deleteHook,
  getDelivery,
  getHook,
  hookKeys,
  listDeliveries,
  listHooks,
  redeliver,
  testHook,
  updateHook,
} from "./api";
import {
  allowlistNote,
  enabledEvents,
  ERROR_CLASSES,
  eventLabel,
  EVENTS,
  headerList,
  hookBody,
  hookDraft,
  hooksLink,
  hookStatus,
  prettyBody,
  TRIGGERS,
  validateHook,
  type Hook,
  type HookDelivery,
  type HookDeliveryDetail,
  type HookDraft,
  type HookErrors,
  type HookScope,
} from "./model";

const STATUS_ICON = {
  success: "check",
  warning: "alert",
  failed: "x",
  neutral: "minus",
} as const;

function HookStatusBadge({ hook }: { hook: Hook }) {
  const format = useFormat();
  const status = hookStatus(hook, format.dateTime);
  return (
    <span className="grid gap-1">
      <Badge
        badge={{
          label: status.label,
          tone: status.tone,
          icon: STATUS_ICON[status.tone],
        }}
        prefix="Status: "
      />
      {status.detail && (
        <span className="text-xs text-muted">{status.detail}</span>
      )}
    </span>
  );
}

function DeliveryStatus({ delivery }: { delivery: HookDelivery }) {
  if (delivery.status === "succeeded")
    return (
      <Badge badge={{ label: "Succeeded", tone: "success", icon: "check" }} />
    );
  if (delivery.status === "pending")
    return (
      <Badge badge={{ label: "Pending", tone: "pending", icon: "clock" }} />
    );
  return <Badge badge={{ label: "Failed", tone: "failed", icon: "x" }} />;
}

/** "Verifying signatures": the scheme exactly as docs/API.md "Webhooks (M6)" documents it. */
export function SignatureHelp() {
  return (
    <Panel className="grid gap-3">
      <h2 className="font-semibold">Verifying signatures</h2>
      <p className="text-sm text-muted">
        BiGit never sends the secret token. Every request carries an HMAC-SHA256
        signature made with it:
      </p>
      <ul className="grid list-disc gap-1.5 pl-5 text-sm">
        <li>
          <code className="font-mono">
            X-BiGit-Signature: sha256=&lt;hex HMAC-SHA256(token, raw body)&gt;
          </code>
        </li>
        <li>
          <code className="font-mono">
            X-BiGit-Signature-V2: t=&lt;timestamp&gt;,sha256=&lt;hex
            HMAC-SHA256(token, &quot;&lt;timestamp&gt;.&lt;delivery
            uuid&gt;.&lt;raw body&gt;&quot;)&gt;
          </code>
        </li>
        <li>
          <code className="font-mono">X-BiGit-Delivery</code> is the same UUID
          for every retry and redelivery of one event (use it to deduplicate);{" "}
          <code className="font-mono">X-BiGit-Timestamp</code> is the Unix time
          of the attempt and <code className="font-mono">X-BiGit-Event</code>{" "}
          names the event, such as <code className="font-mono">Push Hook</code>.
        </li>
      </ul>
      <p className="text-sm text-muted">
        Prefer V2 and reject timestamps more than five minutes old, which stops
        replays. Compare signatures in constant time.
      </p>
      <CodeBlock
        label="Node.js example"
        code={[
          'const { createHmac, timingSafeEqual } = require("node:crypto");',
          "// rawBody: the request body bytes exactly as received.",
          "function verify(headers, rawBody, token) {",
          '  const [t, sig] = headers["x-bigit-signature-v2"].split(",");',
          '  const timestamp = t.slice(2), expected = sig.slice("sha256=".length);',
          "  if (Math.abs(Date.now() / 1000 - Number(timestamp)) > 300) return false;",
          '  const mac = createHmac("sha256", token)',
          '    .update(timestamp + "." + headers["x-bigit-delivery"] + "." + rawBody)',
          '    .digest("hex");',
          "  return mac.length === expected.length &&",
          "    timingSafeEqual(Buffer.from(mac), Buffer.from(expected));",
          "}",
        ].join("\n")}
      />
    </Panel>
  );
}

function TestMenu({
  scope,
  hook,
  disabled,
}: {
  scope: HookScope;
  hook: Hook;
  disabled?: boolean;
}) {
  const client = useQueryClient();
  const test = useMutation({
    mutationFn: (field: string) => testHook(scope, hook.id, field),
    onSuccess: (delivery) => {
      toast.success("Test delivery queued: " + delivery.event_name + ".");
      void client.invalidateQueries({
        queryKey: hookKeys.deliveries(scope, hook.id),
      });
      void client.invalidateQueries({ queryKey: hookKeys.list(scope) });
    },
    onError: (error, field) => {
      if (error instanceof ApiFailure && error.status === 400)
        toast.error(
          "There is nothing to send for “" + eventLabel(field) + "” yet.",
        );
      else toastFailure(error);
    },
  });
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="outline"
          disabled={disabled || test.isPending}
          aria-label={"Test webhook " + hook.url}
        >
          <Send />
          Test
          <ChevronDown />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuLabel className="text-xs text-muted">
          Send a test event
        </DropdownMenuLabel>
        {EVENTS.map((event) => (
          <DropdownMenuItem
            key={event.field}
            onSelect={() => {
              test.mutate(event.field);
            }}
          >
            {event.label}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Create or edit a hook. The secret is write-only: it is never shown, only replaced. */
export function HookForm({
  scope,
  hook,
  onSaved,
  onCancel,
}: {
  scope: HookScope;
  hook?: Hook;
  onSaved: (hook: Hook) => void;
  onCancel?: () => void;
}) {
  const editing = hook !== undefined;
  const hydrated = useHydrated();
  const [draft, setDraft] = useState<HookDraft>(() => hookDraft(hook));
  const [errors, setErrors] = useState<HookErrors>({});
  const [failure, setFailure] = useState("");
  const set = <K extends keyof HookDraft>(key: K, value: HookDraft[K]) => {
    setDraft((current) => ({ ...current, [key]: value }));
    // An edited field's old error no longer applies; the next submit rechecks.
    setErrors((current) =>
      key in current ? { ...current, [key]: undefined } : current,
    );
  };
  const save = useMutation({
    mutationFn: (value: HookDraft) => {
      const body = hookBody(value, editing);
      return editing
        ? updateHook(scope, hook.id, body)
        : createHook(scope, { ...body, token: value.token });
    },
    onSuccess: (saved) => {
      setDraft((current) => ({ ...current, token: "", replaceToken: false }));
      toast.success(editing ? "Webhook saved." : "Webhook created.");
      onSaved(saved);
    },
    onError: (error) => {
      setFailure(
        error instanceof ApiFailure && error.status === 400
          ? (error.detail ??
              "The URL or settings were refused. Local and private destinations and plain http need an outbound allowlist entry.")
          : error instanceof ApiFailure && error.status === 409
            ? (error.detail ??
              "The webhook can’t be saved: the project is archived or already has 100 webhooks.")
            : describeFailure(error),
      );
    },
  });
  const note = errors.url ? undefined : allowlistNote(draft.url);
  const errorText = "text-xs text-red-700 dark:text-red-400";
  return (
    <form
      method="post"
      noValidate
      aria-label={editing ? "Edit webhook" : "Add new webhook"}
      className="grid max-w-3xl gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        setFailure("");
        const found = validateHook(draft, editing);
        setErrors(found);
        if (Object.keys(found).length) return;
        save.mutate(draft);
      }}
    >
      <label className="grid gap-1.5">
        <span className="font-medium">URL</span>
        <Input
          value={draft.url}
          type="url"
          inputMode="url"
          autoComplete="off"
          spellCheck={false}
          maxLength={2048}
          placeholder="https://example.com/hooks"
          aria-invalid={!!errors.url}
          aria-describedby="hook-url-hint"
          className="font-mono"
          onChange={(event) => {
            set("url", event.target.value);
          }}
        />
        <span
          id="hook-url-hint"
          className={errors.url ? errorText : "text-xs text-muted"}
        >
          {errors.url ??
            note ??
            "The URL must be reachable from the BiGit server. Use https."}
        </span>
      </label>
      <label className="grid gap-1.5">
        <span className="font-medium">Name (optional)</span>
        <Input
          value={draft.name}
          maxLength={255}
          aria-invalid={!!errors.name}
          onChange={(event) => {
            set("name", event.target.value);
          }}
        />
      </label>
      <label className="grid gap-1.5">
        <span className="font-medium">Description (optional)</span>
        <textarea
          value={draft.description}
          rows={2}
          maxLength={2048}
          className="w-full rounded-lg border border-zinc-300 bg-panel px-3 py-2 dark:border-zinc-600"
          onChange={(event) => {
            set("description", event.target.value);
          }}
        />
      </label>
      <div className="grid gap-1.5">
        <span className="font-medium" id="hook-token-label">
          Secret token
        </span>
        {editing && !draft.replaceToken ? (
          <div className="flex flex-wrap items-center gap-2">
            <span
              aria-label="Secret token hidden"
              className="font-mono text-muted"
            >
              •••••
            </span>
            <Button
              type="button"
              variant="outline"
              onClick={() => {
                setDraft((current) => ({
                  ...current,
                  replaceToken: true,
                  token: "",
                }));
              }}
            >
              Replace secret token
            </Button>
          </div>
        ) : (
          <div className="flex flex-wrap items-center gap-2">
            <Input
              type="password"
              value={draft.token}
              autoComplete="new-password"
              spellCheck={false}
              maxLength={256}
              aria-labelledby="hook-token-label"
              aria-invalid={!!errors.token}
              aria-describedby="hook-token-hint"
              className="max-w-md flex-1 font-mono"
              onChange={(event) => {
                set("token", event.target.value);
              }}
            />
            {editing && (
              <Button
                type="button"
                variant="ghost"
                onClick={() => {
                  setDraft((current) => ({
                    ...current,
                    replaceToken: false,
                    token: "",
                  }));
                  setErrors((current) => ({ ...current, token: undefined }));
                }}
              >
                Keep current token
              </Button>
            )}
          </div>
        )}
        <span
          id="hook-token-hint"
          className={errors.token ? errorText : "text-xs text-muted"}
        >
          {errors.token ??
            "8 to 256 characters, used to sign every request (X-BiGit-Signature). It is never shown again after saving."}
        </span>
      </div>
      <fieldset className="grid gap-3">
        <legend className="mb-1 font-medium">Trigger</legend>
        {EVENTS.map((event) => (
          <div key={event.field} className="grid gap-2">
            <label className="flex items-start gap-2">
              <input
                type="checkbox"
                className="mt-1 size-4 accent-indigo-600"
                checked={draft[event.field]}
                onChange={(change) => {
                  set(event.field, change.target.checked);
                }}
              />
              <span>
                {event.label}
                <span className="block text-xs text-muted">{event.hint}</span>
              </span>
            </label>
            {event.field === "push_events" && draft.push_events && (
              <div className="ml-6 grid gap-2 rounded-lg border border-line p-3">
                <div
                  role="radiogroup"
                  aria-label="Push events branch filter"
                  className="flex flex-wrap gap-x-4 gap-y-2"
                >
                  {(
                    [
                      ["all_branches", "All branches"],
                      ["wildcard", "Wildcard pattern"],
                      ["regex", "Regular expression"],
                    ] as const
                  ).map(([value, label]) => (
                    <label key={value} className="flex items-center gap-2">
                      <input
                        type="radio"
                        name="branch_filter_strategy"
                        className="size-4 accent-indigo-600"
                        checked={draft.branch_filter_strategy === value}
                        onChange={() => {
                          set("branch_filter_strategy", value);
                        }}
                      />
                      {label}
                    </label>
                  ))}
                </div>
                {draft.branch_filter_strategy !== "all_branches" && (
                  <label className="grid gap-1.5">
                    <span className="text-xs font-medium">
                      {draft.branch_filter_strategy === "regex"
                        ? "Branch name pattern"
                        : "Branch name or wildcard"}
                    </span>
                    <Input
                      value={draft.push_events_branch_filter}
                      className="font-mono"
                      spellCheck={false}
                      maxLength={255}
                      placeholder={
                        draft.branch_filter_strategy === "regex"
                          ? "^(main|release/.*)$"
                          : "release/*"
                      }
                      aria-invalid={!!errors.push_events_branch_filter}
                      aria-describedby="hook-branch-hint"
                      onChange={(change) => {
                        set("push_events_branch_filter", change.target.value);
                      }}
                    />
                    {errors.push_events_branch_filter && (
                      <span id="hook-branch-hint" className={errorText}>
                        {errors.push_events_branch_filter}
                      </span>
                    )}
                  </label>
                )}
              </div>
            )}
          </div>
        ))}
      </fieldset>
      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-1 size-4 accent-indigo-600"
          checked={draft.active}
          onChange={(event) => {
            set("active", event.target.checked);
          }}
        />
        <span>
          Enable webhook
          <span className="block text-xs text-muted">
            Inactive webhooks receive nothing; tests are still sent.
          </span>
        </span>
      </label>
      {hook && hook.alert_status !== "executable" && (
        <p className="rounded-lg border border-amber-600/30 bg-amber-50 p-3 text-sm text-amber-900 dark:bg-amber-400/10 dark:text-amber-200">
          Saving this webhook enables it again and resets its failure count.
        </p>
      )}
      {failure && <Alert>{failure}</Alert>}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" disabled={!hydrated || save.isPending}>
          {save.isPending
            ? "Saving…"
            : editing
              ? "Save changes"
              : "Add webhook"}
        </Button>
        {onCancel && (
          <Button type="button" variant="outline" onClick={onCancel}>
            Cancel
          </Button>
        )}
      </div>
    </form>
  );
}

function scopeTitle(scope: HookScope) {
  return scope.kind === "project"
    ? "Webhooks are sent for events in this project."
    : "Group webhooks are sent for events in every project of this group and its subgroups.";
}

/** Settings > Webhooks: the hook list and the "Add new webhook" form. */
export function HookList({ scope }: { scope: HookScope }) {
  const client = useQueryClient();
  const hooks = useQuery({
    queryKey: hookKeys.list(scope),
    queryFn: () => listHooks(scope),
  });
  const [adding, setAdding] = useState(false);
  const [removing, setRemoving] = useState<Hook>();
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={scope.full_path}
        trail={[{ label: "Settings" }, { label: "Webhooks" }]}
      />
      <Section
        title="Webhook settings"
        description={
          scopeTitle(scope) + " BiGit sends a signed POST request to each URL."
        }
        actions={
          !adding ? (
            <Button
              onClick={() => {
                setAdding(true);
              }}
            >
              <Plus />
              Add new webhook
            </Button>
          ) : undefined
        }
      >
        {adding && (
          <Panel className="grid gap-4">
            <h2 className="text-lg font-semibold">Add new webhook</h2>
            <HookForm
              scope={scope}
              onCancel={() => {
                setAdding(false);
              }}
              onSaved={(hook) => {
                setAdding(false);
                client.setQueryData(
                  hookKeys.list(scope),
                  (current: Hook[] | undefined) =>
                    current
                      ? [...current.filter((item) => item.id !== hook.id), hook]
                      : current,
                );
                void client.invalidateQueries({
                  queryKey: hookKeys.list(scope),
                });
              }}
            />
          </Panel>
        )}
        {hooks.isPending ? (
          <Loading />
        ) : hooks.isError ? (
          <Retry error={hooks.error} refetch={hooks.refetch} />
        ) : hooks.data.length ? (
          <Panel className="p-0 sm:p-0">
            <h2 className="border-b border-line p-4 font-semibold">
              Webhooks ({hooks.data.length})
            </h2>
            <ul className="divide-y divide-line" aria-label="Webhooks">
              {hooks.data.map((hook) => (
                <li
                  key={hook.id}
                  className="grid gap-3 p-4 lg:grid-cols-[minmax(0,1fr)_auto] lg:items-start"
                >
                  <div className="grid min-w-0 gap-1.5">
                    <Link
                      href={hooksLink(scope, hook.id)}
                      className="font-mono font-semibold break-all text-accent hover:underline"
                    >
                      {hook.url}
                    </Link>
                    {hook.name && (
                      <span className="font-medium wrap-anywhere">
                        {hook.name}
                      </span>
                    )}
                    {hook.description && (
                      <span className="text-sm text-muted wrap-anywhere">
                        {hook.description}
                      </span>
                    )}
                    <ul className="flex flex-wrap gap-1" aria-label="Events">
                      {enabledEvents(hook).map((event) => (
                        <li
                          key={event.field}
                          className="rounded-full border border-line px-2 text-xs leading-5"
                        >
                          {event.label}
                        </li>
                      ))}
                      {!enabledEvents(hook).length && (
                        <li className="text-xs text-muted">
                          No events selected
                        </li>
                      )}
                    </ul>
                    <HookStatusBadge hook={hook} />
                  </div>
                  <div className="flex flex-wrap gap-2">
                    <TestMenu scope={scope} hook={hook} />
                    <Button variant="outline" asChild>
                      <Link
                        href={hooksLink(scope, hook.id)}
                        aria-label={"Edit webhook " + hook.url}
                      >
                        <Pencil />
                        Edit
                      </Link>
                    </Button>
                    <Button
                      variant="outline"
                      size="icon"
                      aria-label={"Delete webhook " + hook.url}
                      title="Delete webhook"
                      onClick={() => {
                        setRemoving(hook);
                      }}
                    >
                      <Trash2 />
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          </Panel>
        ) : (
          !adding && (
            <Panel className="grid justify-items-center gap-3 py-12 text-center">
              <Webhook aria-hidden size={36} className="text-accent" />
              <h2 className="text-lg font-semibold">No webhooks enabled</h2>
              <p className="max-w-md text-muted">
                Select “Add new webhook” to send events to another application.
              </p>
            </Panel>
          )
        )}
        <SignatureHelp />
      </Section>
      {removing && (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (!open) setRemoving(undefined);
          }}
          title="Delete webhook?"
          action="Delete webhook"
          conflict="This project is archived; its webhooks can’t be changed."
          onConfirm={async () => {
            await deleteHook(scope, removing.id);
            toast.success("Webhook deleted.");
            await client.invalidateQueries({ queryKey: hookKeys.list(scope) });
          }}
        >
          <p>
            <span className="font-mono break-all">{removing.url}</span> will
            stop receiving events, and its delivery log is removed.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}

/** The area topic whose events refresh the delivery log (features/live). */
const hooksTopic = (scope: HookScope) =>
  scope.kind + ":" + String(scope.id) + ":webhooks";

function useDeliveries(scope: HookScope, hook: number, poll: number | false) {
  return useInfiniteQuery({
    queryKey: hookKeys.deliveries(scope, hook),
    initialPageParam: undefined as number | undefined,
    queryFn: async ({ pageParam }) => {
      const rows = await listDeliveries(scope, hook, pageParam);
      return {
        rows,
        next:
          rows.length === DELIVERIES_PER_PAGE
            ? rows[rows.length - 1].id
            : undefined,
      };
    },
    getNextPageParam: (page) => page.next,
    // Outcomes arrive as events; while those are not delivered, pending
    // deliveries are checked every few seconds instead.
    refetchInterval: (query) =>
      query.state.data?.pages.some((page) =>
        page.rows.some((row) => row.status === "pending"),
      )
        ? poll
        : false,
  });
}

/** The delivery log ("Recent events"). */
export function DeliveryLog({
  scope,
  hook,
}: {
  scope: HookScope;
  hook: number;
}) {
  const poll = useLiveFallback([hooksTopic(scope)], true);
  const deliveries = useDeliveries(scope, hook, poll);
  const items = deliveries.data?.pages.flatMap((page) => page.rows) ?? [];
  return (
    <Panel className="grid gap-3 p-0 sm:p-0">
      <div className="border-b border-line p-4">
        <h2 className="font-semibold">Recent events</h2>
        <p className="text-xs text-muted">
          Deliveries of the last 7 days, newest first. Each retry is its own
          row.
        </p>
      </div>
      {deliveries.isPending ? (
        <div className="p-4">
          <Loading />
        </div>
      ) : deliveries.isError ? (
        <div className="p-4">
          <Retry error={deliveries.error} refetch={deliveries.refetch} />
        </div>
      ) : items.length ? (
        <div className="relative overflow-x-auto">
          <table className="w-full min-w-[44rem] text-sm">
            <caption className="sr-only">Recent deliveries</caption>
            <thead className="border-b border-line text-left text-xs text-muted">
              <tr>
                <th className="p-3 font-semibold">Status</th>
                <th className="p-3 font-semibold">Event</th>
                <th className="p-3 font-semibold">Response</th>
                <th className="p-3 font-semibold">Duration</th>
                <th className="p-3 font-semibold">Attempt</th>
                <th className="p-3 font-semibold">Time</th>
                <th className="p-3">
                  <span className="sr-only">Details</span>
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {items.map((delivery) => (
                <tr key={delivery.id}>
                  <td className="p-3 align-top">
                    <DeliveryStatus delivery={delivery} />
                  </td>
                  <td className="p-3 align-top">
                    {delivery.event_name}
                    <span className="block text-xs text-muted">
                      {TRIGGERS[delivery.trigger] ?? delivery.trigger}
                    </span>
                  </td>
                  <td className="p-3 align-top font-mono text-xs">
                    {delivery.response_status ?? "—"}
                    {delivery.error_class && (
                      <span className="block font-sans text-muted">
                        {ERROR_CLASSES[delivery.error_class] ??
                          delivery.error_class}
                      </span>
                    )}
                  </td>
                  <td className="p-3 align-top text-xs whitespace-nowrap">
                    {delivery.duration_ms === null ||
                    delivery.duration_ms === undefined
                      ? "—"
                      : (delivery.duration_ms / 1000).toFixed(2) + " s"}
                  </td>
                  <td className="p-3 align-top text-xs">{delivery.attempt}</td>
                  <td className="p-3 align-top text-xs">
                    <TimeAgo value={delivery.created_at} />
                  </td>
                  <td className="p-3 text-right align-top">
                    <Link
                      href={hooksLink(scope, hook, delivery.id)}
                      className="text-accent hover:underline"
                      aria-label={
                        "View details of delivery " + String(delivery.id)
                      }
                    >
                      View details
                    </Link>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
          <div className="p-3">
            <LoadMore list={deliveries} />
          </div>
        </div>
      ) : (
        <p className="p-4 text-muted">
          No deliveries yet. Send a test event to check the endpoint.
        </p>
      )}
    </Panel>
  );
}

/** Settings > Webhooks > Edit: the form, test events and the delivery log. */
export function HookEdit({ scope, id }: { scope: HookScope; id: number }) {
  const router = useRouter();
  const client = useQueryClient();
  const hook = useQuery({
    queryKey: hookKeys.hook(scope, id),
    queryFn: () => getHook(scope, id),
  });
  const [removing, setRemoving] = useState(false);
  if (hook.isPending) return <Loading variant="page" />;
  if (hook.isError) return <Retry error={hook.error} refetch={hook.refetch} />;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={scope.full_path}
        trail={[
          { label: "Webhooks", href: hooksLink(scope) },
          { label: "Edit webhook" },
        ]}
      />
      <Section
        title="Edit webhook"
        actions={
          <div className="flex flex-wrap gap-2">
            <TestMenu scope={scope} hook={hook.data} />
            <Button
              variant="outline"
              className="text-red-700 dark:text-red-400"
              onClick={() => {
                setRemoving(true);
              }}
            >
              <Trash2 />
              Delete
            </Button>
          </div>
        }
      >
        <Panel className="grid gap-4">
          <HookStatusBadge hook={hook.data} />
          <HookForm
            key={hook.dataUpdatedAt}
            scope={scope}
            hook={hook.data}
            onSaved={(saved) => {
              client.setQueryData(hookKeys.hook(scope, id), saved);
              void client.invalidateQueries({ queryKey: hookKeys.list(scope) });
            }}
          />
        </Panel>
        <DeliveryLog scope={scope} hook={id} />
      </Section>
      {removing && (
        <ConfirmDialog
          open
          onOpenChange={setRemoving}
          title="Delete webhook?"
          action="Delete webhook"
          conflict="This project is archived; its webhooks can’t be changed."
          onConfirm={async () => {
            await deleteHook(scope, id);
            toast.success("Webhook deleted.");
            await client.invalidateQueries({ queryKey: hookKeys.list(scope) });
            router.push(hooksLink(scope));
          }}
        >
          <p>
            <span className="font-mono break-all">{hook.data.url}</span> will
            stop receiving events.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}

/** Text-only display of a captured body: never parsed as HTML. */
export function BodyText({
  body,
  label,
}: {
  body: string | null | undefined;
  label: string;
}) {
  if (!body) return <p className="text-sm text-muted">Empty</p>;
  return (
    <pre
      tabIndex={0}
      aria-label={label}
      className="max-h-[32rem] overflow-auto rounded-lg border border-line bg-zinc-50 p-3 font-mono text-xs whitespace-pre-wrap break-all dark:bg-zinc-900"
    >
      {prettyBody(body)}
    </pre>
  );
}

/**
 * The stored response excerpt. The API omits the body when nothing answered,
 * and for a destination reached only through the outbound allowlist (an
 * internal service, docs/API.md "Webhooks"), whose answer is never stored.
 */
export function ResponseBody({
  delivery,
}: {
  delivery: Pick<
    HookDeliveryDetail,
    "status" | "response_status" | "response_body"
  >;
}) {
  if (delivery.response_body !== null && delivery.response_body !== undefined)
    return (
      <>
        <p className="text-xs text-muted">The first 16 KiB, shown as text.</p>
        <BodyText body={delivery.response_body} label="Response body" />
      </>
    );
  if (delivery.status === "pending")
    return <p className="text-sm text-muted">Waiting for the response.</p>;
  if (
    delivery.response_status === null ||
    delivery.response_status === undefined
  )
    return <p className="text-sm text-muted">No response was received.</p>;
  return (
    <p className="text-sm text-muted">
      Not stored. BiGit doesn’t keep the response body of an internal
      destination (one reached through the administrator’s outbound allowlist)
      and keeps only its content type, length and date headers. Check the
      receiver’s own logs.
    </p>
  );
}

export function Headers({
  headers,
  label,
}: {
  headers: unknown;
  label: string;
}) {
  const list = headerList(headers);
  if (!list.length) return <p className="text-sm text-muted">None</p>;
  return (
    <dl
      aria-label={label}
      className="grid gap-1 rounded-lg border border-line p-3 font-mono text-xs"
    >
      {list.map(([name, value]) => (
        <div
          key={name}
          className="grid gap-x-3 sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)]"
        >
          <dt className="font-semibold break-all">{name}</dt>
          <dd className="break-all text-muted">{value}</dd>
        </div>
      ))}
    </dl>
  );
}

/** One delivery: request headers and body, the response excerpt, and Redeliver. */
export function DeliveryDetail({
  scope,
  hook,
  id,
}: {
  scope: HookScope;
  hook: number;
  id: number;
}) {
  const router = useRouter();
  const client = useQueryClient();
  const hydrated = useHydrated();
  const format = useFormat();
  // Outcomes arrive as events; while those are not delivered, a pending
  // delivery is checked every few seconds instead.
  const poll = useLiveFallback([hooksTopic(scope)], true);
  const delivery = useQuery({
    queryKey: hookKeys.delivery(scope, hook, id),
    queryFn: () => getDelivery(scope, hook, id),
    refetchInterval: (query) =>
      query.state.data?.status === "pending" ? poll : false,
  });
  const again = useMutation({
    mutationFn: () => redeliver(scope, hook, id),
    onSuccess: (queued) => {
      toast.success("Redelivery queued.");
      void client.invalidateQueries({
        queryKey: hookKeys.deliveries(scope, hook),
      });
      router.push(hooksLink(scope, hook, queued.id));
    },
    onError: (error) => {
      toastFailure(
        error,
        "This delivery is still pending. Wait for it to finish, then redeliver.",
      );
    },
  });
  if (delivery.isPending) return <Loading variant="page" />;
  if (delivery.isError)
    return <Retry error={delivery.error} refetch={delivery.refetch} />;
  const data = delivery.data;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs
        path={scope.full_path}
        trail={[
          { label: "Webhooks", href: hooksLink(scope) },
          { label: "Edit webhook", href: hooksLink(scope, hook) },
          { label: "Delivery " + String(id) },
        ]}
      />
      <Section
        title={data.event_name}
        description={"Delivery " + data.delivery_uuid}
        actions={
          <Button
            disabled={!hydrated || again.isPending || data.status === "pending"}
            onClick={() => {
              again.mutate();
            }}
          >
            <Send />
            {again.isPending ? "Queuing…" : "Redeliver"}
          </Button>
        }
      >
        <Panel className="grid gap-4">
          <dl className="grid grid-cols-[repeat(auto-fit,minmax(11rem,1fr))] gap-4">
            <Fact term="Status">
              <DeliveryStatus delivery={data} />
            </Fact>
            <Fact term="Response code">{data.response_status ?? "—"}</Fact>
            <Fact term="Error">
              {data.error_class
                ? (ERROR_CLASSES[data.error_class] ?? data.error_class)
                : "—"}
            </Fact>
            <Fact term="Duration">
              {data.duration_ms === null || data.duration_ms === undefined
                ? "—"
                : String(data.duration_ms) + " ms"}
            </Fact>
            <Fact term="Trigger">
              {TRIGGERS[data.trigger] ?? data.trigger} · attempt {data.attempt}
            </Fact>
            <Fact term="Created">{format.dateTime(data.created_at)}</Fact>
            <Fact term="URL">
              <span className="font-mono text-xs break-all">{data.url}</span>
            </Fact>
          </dl>
        </Panel>
        <Panel className="grid gap-3">
          <h2 className="font-semibold">Request headers</h2>
          <Headers headers={data.request_headers} label="Request headers" />
          <h2 className="font-semibold">Request body</h2>
          <BodyText body={data.request_body} label="Request body" />
        </Panel>
        <Panel className="grid gap-3">
          <h2 className="font-semibold">Response headers</h2>
          <Headers headers={data.response_headers} label="Response headers" />
          <h2 className="font-semibold">Response body</h2>
          <ResponseBody delivery={data} />
        </Panel>
      </Section>
    </div>
  );
}

function Pages({ scope, route }: { scope: HookScope; route: string[] }) {
  const [, , hook, , delivery] = route;
  if (delivery)
    return (
      <DeliveryDetail
        key={delivery}
        scope={scope}
        hook={Number(hook)}
        id={Number(delivery)}
      />
    );
  if (hook) return <HookEdit key={hook} scope={scope} id={Number(hook)} />;
  return <HookList scope={scope} />;
}

/** Project Settings > Webhooks (Maintainer) and group Settings > Webhooks (Owner). */
export function WebhookPages({
  item,
  route,
}: {
  item: Project | Group;
  route: string[];
}) {
  const project = "visibility" in item;
  if (item.access_level < (project ? 40 : 50)) return <NotFound what="page" />;
  const scope: HookScope = {
    kind: project ? "project" : "group",
    id: item.id,
    full_path: item.full_path,
  };
  return (
    <Suspense fallback={<Loading variant="page" />}>
      <Pages scope={scope} route={route} />
    </Suspense>
  );
}
