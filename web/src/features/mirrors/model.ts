import type { Models } from "@/lib/api/client";

export type Mirror = Models["Mirror"];

/** The mirror form's values (`username`/`password` are typed, never loaded). */
export type MirrorForm = {
  direction: "pull" | "push";
  url: string;
  auth_method: "none" | "password";
  username: string;
  password: string;
  enabled: boolean;
  only_protected_branches: boolean;
  keep_divergent_refs: boolean;
  mirror_overwrites_diverged_branches: boolean;
  mirror_trigger_builds: boolean;
  interval_minutes: number;
};

export function emptyForm(): MirrorForm {
  return {
    direction: "pull",
    url: "",
    auth_method: "none",
    username: "",
    password: "",
    enabled: true,
    only_protected_branches: false,
    keep_divergent_refs: false,
    mirror_overwrites_diverged_branches: false,
    mirror_trigger_builds: false,
    interval_minutes: 30,
  };
}

/** The form for an existing mirror: credentials stay empty (write-only). */
export function formOf(mirror: Mirror): MirrorForm {
  return {
    direction: mirror.direction === "push" ? "push" : "pull",
    url: mirror.url,
    auth_method: mirror.auth_method === "password" ? "password" : "none",
    username: "",
    password: "",
    enabled: mirror.enabled,
    only_protected_branches: mirror.only_protected_branches,
    keep_divergent_refs: mirror.keep_divergent_refs,
    mirror_overwrites_diverged_branches:
      mirror.mirror_overwrites_diverged_branches,
    mirror_trigger_builds: mirror.mirror_trigger_builds,
    interval_minutes: mirror.interval_minutes,
  };
}

/**
 * Remote URLs as the server accepts them: `https` (plain `http` only for
 * allowlisted hosts, which the server checks), no credentials, query or
 * fragment. SSH remotes are not supported.
 */
export function remoteUrlProblem(value: string) {
  const text = value.trim();
  if (!text) return "Enter the Git repository URL.";
  if (/^[\w.-]+@[\w.-]+:/.test(text) || text.startsWith("ssh://"))
    return "SSH remotes are not supported. Use the repository’s HTTPS URL.";
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return "Enter a full URL, for example https://example.com/group/project.git.";
  }
  if (url.protocol !== "https:" && url.protocol !== "http:")
    return "The URL must start with https://.";
  if (url.username || url.password)
    return "Put the username and password in their own fields, not in the URL.";
  if (url.search || url.hash)
    return "The URL can’t contain a query (?) or a fragment (#).";
  return undefined;
}

/**
 * The request body: create sends everything; edit sends what changed.
 * Credentials are sent only when typed, and are required again when the URL
 * or the authentication method changes (the server answers 400 otherwise).
 */
export function mirrorBody(
  form: MirrorForm,
  existing?: Mirror,
):
  | { create: Models["CreateMirror"] }
  | { update: Models["UpdateMirror"] }
  | { problem: string } {
  const urlProblem = remoteUrlProblem(form.url);
  if (urlProblem) return { problem: urlProblem };
  if (
    !Number.isInteger(form.interval_minutes) ||
    form.interval_minutes < 5 ||
    form.interval_minutes > 1440
  )
    return { problem: "The interval must be between 5 and 1440 minutes." };
  const password = form.auth_method === "password";
  const typed = !!form.username.trim() || !!form.password;
  const credentials =
    password && typed
      ? {
          username: form.username.trim() || undefined,
          password: form.password || undefined,
        }
      : {};
  const flags = {
    enabled: form.enabled,
    only_protected_branches: form.only_protected_branches,
    keep_divergent_refs:
      form.direction === "push" ? form.keep_divergent_refs : false,
    mirror_overwrites_diverged_branches:
      form.direction === "pull"
        ? form.mirror_overwrites_diverged_branches
        : false,
    mirror_trigger_builds:
      form.direction === "pull" ? form.mirror_trigger_builds : false,
    interval_minutes: form.interval_minutes,
  };
  if (!existing) {
    if (password && !form.password)
      return { problem: "Enter the password or access token." };
    return {
      create: {
        direction: form.direction,
        url: form.url.trim(),
        auth_method: form.auth_method,
        ...credentials,
        ...flags,
      },
    };
  }
  const urlChanged = form.url.trim() !== existing.url;
  const methodChanged = form.auth_method !== existing.auth_method;
  if (password && (urlChanged || methodChanged) && !form.password)
    return {
      problem:
        "Enter the password or access token again: stored credentials are not reused for a new URL or method.",
    };
  const body: Models["UpdateMirror"] = { ...flags, ...credentials };
  if (urlChanged) body.url = form.url.trim();
  if (methodChanged || urlChanged) body.auth_method = form.auth_method;
  return { update: body };
}

export const STATUS_TEXT: Record<string, string> = {
  none: "Never updated",
  scheduled: "Update scheduled",
  started: "Updating",
  finished: "Updated",
  failed: "Failed",
};

export const isRunning = (mirror: Pick<Mirror, "update_status">) =>
  mirror.update_status === "scheduled" || mirror.update_status === "started";
