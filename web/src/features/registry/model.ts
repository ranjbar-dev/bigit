import { z } from "zod";
import type { Models } from "@/lib/api/client";
import { projectLink } from "@/features/issues/model";

export type RegistryRepository = Models["RegistryRepository"];
export type RegistryTag = Models["RegistryTag"];
export type TagDetail = Models["RegistryTagDetail"];
export type ScanSummary = Models["ScanSummary"];
export type SignatureBadge = Models["SignatureBadge"];
export type Vulnerability = Models["Vulnerability"];
export type CleanupPolicy = Models["CleanupPolicy"];
export type SigningKey = Models["SigningKey"];

const ID = /^[1-9]\d{0,17}$/;
/** OCI tag names: `[A-Za-z0-9_][A-Za-z0-9._-]{0,127}`. */
export const TAG = /^[A-Za-z0-9_][A-Za-z0-9._-]{0,127}$/;

/**
 * "Deploy > Container registry" and "Deploy > Package registry" pages under
 * `/-/` (GitLab's URLs): `container_registry[/<repository id>[/tags/<tag>]]`,
 * `packages[/<package id>]` and `settings/registry`. Groups have
 * `settings/registry` (signing keys) only.
 */
export function registryRoute(route: string[], group = false) {
  const [view, argument, action, tag] = route;
  if (view === "settings") return route.length === 2 && argument === "registry";
  if (group) return false;
  if (view === "container_registry")
    return (
      route.length === 1 ||
      (route.length === 2 && ID.test(argument)) ||
      (route.length === 4 &&
        ID.test(argument) &&
        action === "tags" &&
        TAG.test(tag))
    );
  if (view === "packages")
    return route.length === 1 || (route.length === 2 && ID.test(argument));
  return false;
}

export const registryLink = (
  project: { full_path: string },
  repository?: number,
  tag?: string,
) =>
  repository === undefined
    ? projectLink(project, "container_registry")
    : tag === undefined
      ? projectLink(project, "container_registry", String(repository))
      : projectLink(
          project,
          "container_registry",
          String(repository),
          "tags",
          tag,
        );

export const packagesLink = (project: { full_path: string }, id?: number) =>
  id === undefined
    ? projectLink(project, "packages")
    : projectLink(project, "packages", String(id));

// --- Permissions ---------------------------------------------------------------

/** docs/API.md "Registry and packages" and REGISTRY.md (who may do what). */
export function registryPermissions(
  project: Pick<Models["Project"], "access_level" | "archived" | "visibility">,
) {
  const level = project.access_level;
  const writable = !project.archived;
  return {
    read: level >= 20 || project.visibility === "internal",
    rescan: writable && level >= 30,
    remove: writable && level >= 40,
    settings: level >= 40,
  };
}

// --- Badges --------------------------------------------------------------------

export type Tone =
  "success" | "warning" | "failed" | "running" | "pending" | "neutral";
export type ScanIcon =
  "check" | "alert" | "x" | "spinner" | "clock" | "minus" | "shield";

export type Badge = {
  label: string;
  tone: Tone;
  icon: ScanIcon;
  detail?: string;
};

export const SEVERITIES = [
  "CRITICAL",
  "HIGH",
  "MEDIUM",
  "LOW",
  "UNKNOWN",
] as const;
export type Severity = (typeof SEVERITIES)[number];
export const SEVERITY_LABEL: Record<Severity, string> = {
  CRITICAL: "Critical",
  HIGH: "High",
  MEDIUM: "Medium",
  LOW: "Low",
  UNKNOWN: "Unknown",
};
export const SEVERITY_TONE: Record<Severity, Tone> = {
  CRITICAL: "failed",
  HIGH: "failed",
  MEDIUM: "warning",
  LOW: "neutral",
  UNKNOWN: "neutral",
};

export function severityOf(value: string): Severity {
  const upper = value.toUpperCase();
  return (SEVERITIES as readonly string[]).includes(upper)
    ? (upper as Severity)
    : "UNKNOWN";
}

/** "2 critical, 1 high" (only the non-zero counts, most severe first). */
export function scanCounts(scan: ScanSummary) {
  const counts: [number, string][] = [
    [scan.critical, "critical"],
    [scan.high, "high"],
    [scan.medium, "medium"],
    [scan.low, "low"],
    [scan.unknown, "unknown"],
  ];
  return counts
    .filter(([count]) => count > 0)
    .map(([count, name]) => String(count) + " " + name)
    .join(", ");
}

export const findingsTotal = (scan: ScanSummary) =>
  scan.critical + scan.high + scan.medium + scan.low + scan.unknown;

/**
 * The scan badge for every server state (`ScanSummary.status`): icon and
 * text, never colour alone. A finished scan is coloured by its most severe
 * finding.
 */
export function scanBadge(scan: ScanSummary): Badge {
  switch (scan.status) {
    case "not_scanned":
      return { label: "Not scanned", tone: "neutral", icon: "minus" };
    case "pending":
      return { label: "Scan pending", tone: "pending", icon: "clock" };
    case "scanning":
      return { label: "Scanning", tone: "running", icon: "spinner" };
    case "failed":
      return {
        label: "Scan failed",
        tone: "failed",
        icon: "x",
        detail: scan.error ?? undefined,
      };
    case "unsupported":
      return {
        label: "Not scannable",
        tone: "neutral",
        icon: "minus",
        detail: "Only container images are scanned.",
      };
    case "done": {
      if (!findingsTotal(scan))
        return { label: "No vulnerabilities", tone: "success", icon: "shield" };
      const tone: Tone =
        scan.critical || scan.high
          ? "failed"
          : scan.medium
            ? "warning"
            : "neutral";
      return { label: scanCounts(scan), tone, icon: "alert" };
    }
    default:
      return {
        label: "Scan " + scan.status.replaceAll("_", " "),
        tone: "neutral",
        icon: "minus",
      };
  }
}

export const scanInProgress = (scan: ScanSummary) =>
  scan.status === "pending" || scan.status === "scanning";

/** The cosign badge (REGISTRY.md "Signing"). */
export function signatureBadge(signature: SignatureBadge): Badge {
  switch (signature.status) {
    case "verified":
      return {
        label: signature.key_name
          ? "Verified · " + signature.key_name
          : "Verified",
        tone: "success",
        icon: "check",
        detail: signature.key_name
          ? "Signed with the trusted key “" + signature.key_name + "”."
          : "Signed with a trusted key.",
      };
    case "unknown_key":
      return {
        label: "Signed – unknown key",
        tone: "warning",
        icon: "alert",
        detail:
          "Signed, but no trusted key of this project, its groups or the instance verifies the signature.",
      };
    case "unsigned":
      return { label: "Unsigned", tone: "neutral", icon: "minus" };
    case "pending":
      return {
        label: "Signature not checked yet",
        tone: "pending",
        icon: "clock",
      };
    default:
      return {
        label: signature.status.replaceAll("_", " "),
        tone: "neutral",
        icon: "minus",
      };
  }
}

// --- Formatting ------------------------------------------------------------------

/** `sha256:0123456789ab` (GitLab shows the first 12 hex digits). */
export function shortDigest(digest: string) {
  const [algorithm, hex] = digest.includes(":")
    ? digest.split(":", 2)
    : ["", digest];
  const short = hex.slice(0, 12);
  return algorithm ? algorithm + ":" + short : short;
}

export function platformLabel(platform: Models["RegistryPlatform"]) {
  return (
    platform.os +
    "/" +
    platform.architecture +
    (platform.variant ? "/" + platform.variant : "")
  );
}

/** The "CLI commands" dropdown of GitLab's registry page, with a token, never a password. */
export function registryCommands(host: string, prefix: string) {
  return {
    login: "docker login " + host,
    build: "docker build -t " + prefix + " .",
    push: "docker push " + prefix,
  };
}

// --- Cleanup policy -------------------------------------------------------------

export const CADENCES = [
  ["1d", "Every day"],
  ["7d", "Every week"],
  ["14d", "Every two weeks"],
  ["1month", "Every month"],
  ["3month", "Every three months"],
] as const;
export const KEEP_N = [1, 5, 10, 25, 50, 100] as const;
export const OLDER_THAN = [
  ["7d", "7 days"],
  ["14d", "14 days"],
  ["30d", "30 days"],
  ["60d", "60 days"],
  ["90d", "90 days"],
] as const;

/**
 * Checks a tag name pattern the way the server can run it: RE2 syntax
 * (no look-around or back-references), at most 255 characters, and valid as
 * a regular expression. The server stays the authority (it answers 400).
 */
export function regexProblem(value: string) {
  if (value.length > 255) return "Use at most 255 characters.";
  if (/\(\?<?[=!]/.test(value))
    return "Look-ahead and look-behind are not supported (RE2 syntax).";
  if (/\\[1-9]|\\k</.test(value))
    return "Back-references are not supported (RE2 syntax).";
  try {
    new RegExp("^(?:" + value + ")$", "u");
  } catch {
    return "Enter a valid regular expression.";
  }
  return undefined;
}

const optionalRegex = z
  .string()
  .trim()
  .superRefine((value, context) => {
    const problem = value ? regexProblem(value) : undefined;
    if (problem) context.addIssue({ code: "custom", message: problem });
  })
  .transform((value) => value || null);

export const cleanupSchema = z.object({
  enabled: z.boolean(),
  cadence: z.enum(CADENCES.map(([value]) => value) as ["1d", ...string[]]),
  keep_n: z
    .string()
    .transform((value) => (value ? Number(value) : null))
    .refine(
      (value) =>
        value === null || (KEEP_N as readonly number[]).includes(value),
      {
        error: "Choose how many tags to keep.",
      },
    ),
  older_than: z
    .string()
    .transform((value) => value || null)
    .refine(
      (value) =>
        value === null || OLDER_THAN.some(([option]) => option === value),
      { error: "Choose an age." },
    ),
  name_regex: optionalRegex,
  name_regex_keep: optionalRegex,
});
export type CleanupDraft = z.input<typeof cleanupSchema>;

export function cleanupDraft(policy: CleanupPolicy): CleanupDraft {
  return {
    enabled: policy.enabled,
    cadence: policy.cadence,
    keep_n:
      policy.keep_n === null || policy.keep_n === undefined
        ? ""
        : String(policy.keep_n),
    older_than: policy.older_than ?? "",
    name_regex: policy.name_regex ?? "",
    name_regex_keep: policy.name_regex_keep ?? "",
  };
}

// --- Signing keys -----------------------------------------------------------------

export const signingKeySchema = z.object({
  name: z
    .string()
    .trim()
    .min(1, "Enter a name.")
    .max(100, "Use at most 100 characters."),
  public_key: z
    .string()
    .trim()
    .regex(
      /^-----BEGIN PUBLIC KEY-----\r?\n[A-Za-z0-9+/=\r\n]+-----END PUBLIC KEY-----$/,
      "Paste one PEM public key (the contents of cosign.pub).",
    ),
});
