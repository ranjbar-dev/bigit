import type { Models } from "@/lib/api/client";

export type Hook = Models["Hook"];
export type HookDelivery = Models["HookDelivery"];
export type HookDeliveryDetail = Models["HookDeliveryDetail"];

export type HookScope =
  | { kind: "project"; id: number; full_path: string }
  | { kind: "group"; id: number; full_path: string };

const ID = /^[1-9]\d{0,17}$/;

/**
 * Settings > Webhooks (FRONTEND.md routes): `settings/webhooks`,
 * `settings/webhooks/<id>` (edit and recent events) and
 * `settings/webhooks/<id>/hook_logs/<delivery id>` for projects and groups.
 */
export function webhooksRoute(route: string[]) {
  const [settings, view, hook, logs, delivery] = route;
  if (settings !== "settings" || view !== "webhooks") return false;
  return (
    route.length === 2 ||
    (route.length === 3 && ID.test(hook)) ||
    (route.length === 5 &&
      ID.test(hook) &&
      logs === "hook_logs" &&
      ID.test(delivery))
  );
}

export const hooksLink = (
  scope: { full_path: string },
  hook?: number,
  delivery?: number,
) =>
  "/" +
  scope.full_path +
  "/-/settings/webhooks" +
  (hook === undefined ? "" : "/" + String(hook)) +
  (delivery === undefined ? "" : "/hook_logs/" + String(delivery));

/** Event fields in GitLab's order, with the `X-BiGit-Event` names. */
export const EVENTS = [
  {
    field: "push_events",
    label: "Push events",
    hint: "A push to the repository.",
    event: "Push Hook",
  },
  {
    field: "tag_push_events",
    label: "Tag push events",
    hint: "A new tag is pushed to the repository.",
    event: "Tag Push Hook",
  },
  {
    field: "note_events",
    label: "Comments",
    hint: "A comment is made or edited on an issue or merge request.",
    event: "Note Hook",
  },
  {
    field: "confidential_note_events",
    label: "Confidential comments",
    hint: "A comment is made or edited on a confidential issue.",
    event: "Confidential Note Hook",
  },
  {
    field: "issues_events",
    label: "Issue events",
    hint: "An issue is created, updated, closed or reopened.",
    event: "Issue Hook",
  },
  {
    field: "confidential_issues_events",
    label: "Confidential issue events",
    hint: "A confidential issue is created, updated, closed or reopened.",
    event: "Confidential Issue Hook",
  },
  {
    field: "merge_requests_events",
    label: "Merge request events",
    hint: "A merge request is created, updated, approved, merged or closed.",
    event: "Merge Request Hook",
  },
  {
    field: "job_events",
    label: "Job events",
    hint: "A job’s status changes.",
    event: "Job Hook",
  },
  {
    field: "pipeline_events",
    label: "Pipeline events",
    hint: "A pipeline’s status changes.",
    event: "Pipeline Hook",
  },
] as const;
export type EventField = (typeof EVENTS)[number]["field"];

export const eventLabel = (field: string) =>
  EVENTS.find((event) => event.field === field)?.label ??
  field.replaceAll("_", " ");

export const enabledEvents = (hook: Pick<Hook, EventField>) =>
  EVENTS.filter((event) => hook[event.field]);

// --- URL validation (mirrors bigit-core net::target::parse) -------------------------

const MAX_URL = 2048;

/**
 * The server's syntax rules for a hook URL: http(s) with `://`, no user
 * info, ASCII without spaces or control characters, a canonical host, a
 * port other than 0, at most 2048 bytes. Whether the destination is allowed
 * (public address, https, port) is checked by the server against the
 * outbound allowlist, which only administrators can read.
 */
export function urlProblem(raw: string) {
  const value = raw.trim();
  if (!value) return "Enter a URL.";
  if (value.length > MAX_URL) return "URLs can have at most 2048 characters.";
  if (/[\s\u0000-\u001f\u007f]|[^\u0000-\u007f]/.test(value))
    return "URLs can’t contain spaces or non-ASCII characters (use punycode).";
  if (!/^https?:\/\//i.test(value))
    return "Use an https:// URL (or http:// for allowlisted destinations).";
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return "Enter a valid URL.";
  }
  if (url.username || url.password || /^https?:\/\/[^/?#]*@/i.test(value))
    return "Remove the user name and password from the URL. Use the secret token to authenticate.";
  if (!url.hostname) return "Enter a valid URL.";
  const written = /^https?:\/\/([^/?#]+)/i.exec(value)?.[1] ?? "";
  const host = written.startsWith("[")
    ? written.slice(0, written.indexOf("]") + 1)
    : written.replace(/:\d*$/, "");
  if (
    !host.startsWith("[") &&
    host.toLowerCase() !== url.hostname.toLowerCase()
  )
    return "Write the host name in its canonical form.";
  if (url.port === "0") return "Port 0 is not allowed.";
  return undefined;
}

const PRIVATE_V4 = [
  /^127\./,
  /^10\./,
  /^192\.168\./,
  /^172\.(1[6-9]|2\d|3[01])\./,
  /^169\.254\./,
  /^100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7])\./,
  /^0\./,
];

/**
 * Why the server will refuse this destination unless an administrator
 * allowlists it (shown as a hint; the server decides).
 */
export function allowlistNote(raw: string) {
  let url: URL;
  try {
    url = new URL(raw.trim());
  } catch {
    return undefined;
  }
  const host = url.hostname.toLowerCase().replace(/^\[|\]$/g, "");
  const local =
    host === "localhost" ||
    host.endsWith(".localhost") ||
    !host.includes(".") ||
    PRIVATE_V4.some((range) => range.test(host)) ||
    host === "::1" ||
    /^f[cd]/.test(host) ||
    /^fe80:/.test(host);
  const port = url.port ? Number(url.port) : undefined;
  const reasons: string[] = [];
  if (url.protocol === "http:") reasons.push("plain http");
  if (local) reasons.push("a local or private address");
  if (port !== undefined && port < 1024 && port !== 80 && port !== 443)
    reasons.push("port " + String(port));
  if (!reasons.length) return undefined;
  return (
    "This URL uses " +
    reasons.join(" and ") +
    ". It is refused unless an administrator adds the destination to the outbound allowlist."
  );
}

// --- Form ----------------------------------------------------------------------

export type HookDraft = {
  url: string;
  name: string;
  description: string;
  /** "" keeps the stored secret when editing. */
  token: string;
  replaceToken: boolean;
  active: boolean;
  branch_filter_strategy: "all_branches" | "wildcard" | "regex";
  push_events_branch_filter: string;
} & Record<EventField, boolean>;

export function hookDraft(hook?: Hook): HookDraft {
  const events = Object.fromEntries(
    EVENTS.map(({ field }) => [
      field,
      hook ? hook[field] : field === "push_events",
    ]),
  ) as Record<EventField, boolean>;
  const strategy = hook?.branch_filter_strategy;
  return {
    url: hook?.url ?? "",
    name: hook?.name ?? "",
    description: hook?.description ?? "",
    token: "",
    replaceToken: !hook,
    active: hook?.active ?? true,
    branch_filter_strategy:
      strategy === "regex" || strategy === "all_branches"
        ? strategy
        : hook
          ? "wildcard"
          : "all_branches",
    push_events_branch_filter: hook?.push_events_branch_filter ?? "",
    ...events,
  };
}

export type HookErrors = Partial<
  Record<
    "url" | "token" | "name" | "description" | "push_events_branch_filter",
    string
  >
>;

/** Client-side checks that mirror the server's (docs/API.md "Webhooks (M6)"). */
export function validateHook(draft: HookDraft, editing: boolean): HookErrors {
  const errors: HookErrors = {};
  const url = urlProblem(draft.url);
  if (url) errors.url = url;
  if (!editing || draft.replaceToken) {
    const length = Array.from(draft.token).length;
    if (/[\u0000-\u001f\u007f]/.test(draft.token))
      errors.token = "The secret token can’t contain control characters.";
    else if (length < 8 || length > 256)
      errors.token = "Enter a secret token of 8 to 256 characters.";
  }
  if (draft.name.length > 255) errors.name = "Use at most 255 characters.";
  if (draft.description.length > 2048)
    errors.description = "Use at most 2048 characters.";
  if (draft.push_events && draft.branch_filter_strategy !== "all_branches") {
    const filter = draft.push_events_branch_filter.trim();
    if (!filter)
      errors.push_events_branch_filter =
        "Enter a branch name or pattern, or choose All branches.";
    else if (filter.length > 255)
      errors.push_events_branch_filter = "Use at most 255 characters.";
    else if (draft.branch_filter_strategy === "regex") {
      try {
        new RegExp(filter, "u");
      } catch {
        errors.push_events_branch_filter = "Enter a valid regular expression.";
      }
    }
  }
  return errors;
}

/** The request body; the token is sent only when it was entered (write-only). */
export function hookBody(draft: HookDraft, editing: boolean) {
  const events = Object.fromEntries(
    EVENTS.map(({ field }) => [field, draft[field]]),
  ) as Record<EventField, boolean>;
  return {
    url: draft.url.trim(),
    name: draft.name.trim(),
    description: draft.description.trim(),
    active: draft.active,
    branch_filter_strategy: draft.branch_filter_strategy,
    push_events_branch_filter:
      draft.branch_filter_strategy === "all_branches"
        ? ""
        : draft.push_events_branch_filter.trim(),
    ...events,
    ...(!editing || draft.replaceToken ? { token: draft.token } : {}),
  };
}

// --- Status ----------------------------------------------------------------------

export type HookStatus = {
  label: string;
  tone: "success" | "warning" | "failed" | "neutral";
  detail?: string;
};

export function hookStatus(
  hook: Pick<
    Hook,
    "active" | "alert_status" | "disabled_until" | "recent_failures"
  >,
  formatTime: (value: string) => string,
): HookStatus {
  if (!hook.active)
    return {
      label: "Inactive",
      tone: "neutral",
      detail: "Turned off; it receives nothing.",
    };
  switch (hook.alert_status) {
    case "temporarily_disabled":
      return {
        label: "Temporarily disabled",
        tone: "warning",
        detail:
          "Paused after " +
          String(hook.recent_failures) +
          " consecutive failed deliveries" +
          (hook.disabled_until
            ? " until " + formatTime(hook.disabled_until)
            : "") +
          ". Save the webhook or send a successful test to enable it again.",
      };
    case "disabled":
      return {
        label: "Disabled",
        tone: "failed",
        detail:
          "Disabled after " +
          String(hook.recent_failures) +
          " consecutive failed deliveries. Save the webhook to enable it again.",
      };
    default:
      return { label: "Executable", tone: "success" };
  }
}

export const ERROR_CLASSES: Record<string, string> = {
  blocked: "Destination blocked (not on the outbound allowlist)",
  invalid_url: "Invalid URL",
  dns: "DNS lookup failed",
  connect: "Connection failed",
  tls: "TLS error",
  timeout: "Timed out",
  too_many_redirects: "Too many redirects",
  redirects: "Too many redirects",
  protocol: "HTTP protocol error",
  http_status: "Error response",
  rate_limited: "Rate limited (will retry)",
  payload_too_large: "Payload too large",
  hook_disabled: "Webhook disabled",
  hook_paused: "Webhook paused",
};

export const TRIGGERS: Record<string, string> = {
  event: "Event",
  retry: "Retry",
  redelivery: "Redelivery",
  test: "Test",
};

/** Request and response headers as sorted `[name, value]` text pairs. */
export function headerList(headers: unknown): [string, string][] {
  if (typeof headers !== "object" || headers === null) return [];
  return Object.entries(headers as Record<string, unknown>)
    .map(([name, value]): [string, string] => [
      name,
      Array.isArray(value)
        ? value.map(String).join(", ")
        : typeof value === "string"
          ? value
          : JSON.stringify(value),
    ])
    .sort(([a], [b]) => a.localeCompare(b));
}

/** Pretty-prints a JSON body; anything else is returned unchanged (always shown as text). */
export function prettyBody(body: string) {
  try {
    return JSON.stringify(JSON.parse(body), null, 2);
  } catch {
    return body;
  }
}
