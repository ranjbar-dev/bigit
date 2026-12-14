import { z } from "zod";
import type { Models } from "@/lib/api/client";
import { markdownTooLong } from "@/features/markdown/format";

export type Release = Models["Release"];
export type ReleaseLink = Models["ReleaseLink"];

export const LINK_TYPES = {
  other: "Other",
  runbook: "Runbook",
  package: "Package",
  image: "Image",
} as const;
export type LinkType = keyof typeof LINK_TYPES;
export const MAX_LINKS = 50;

/** `http(s)` URLs without credentials, at most 2048 characters (docs/API.md, Releases). */
export function linkUrlProblem(value: string) {
  const text = value.trim();
  if (!text) return "Enter a URL.";
  if (text.length > 2048) return "URLs can have at most 2048 characters.";
  let url: URL;
  try {
    url = new URL(text);
  } catch {
    return "Enter a full URL, starting with https://.";
  }
  if (url.protocol !== "https:" && url.protocol !== "http:")
    return "Only http and https URLs are allowed.";
  if (url.username || url.password)
    return "URLs can’t contain a username or password.";
  return undefined;
}

const link = z.object({
  id: z.number().optional(),
  name: z
    .string()
    .trim()
    .min(1, "Every asset link needs a name.")
    .max(255, "Link names can have at most 255 characters."),
  url: z.string().superRefine((value, context) => {
    const problem = linkUrlProblem(value);
    if (problem) context.addIssue({ code: "custom", message: problem });
  }),
  link_type: z.enum(["other", "runbook", "package", "image"]),
});

/** The release form (tag, title, notes, date, milestones, asset links). */
export const releaseSchema = z.object({
  tag_name: z
    .string()
    .trim()
    .min(1, "Choose or create a tag.")
    .max(255, "Tag names can have at most 255 characters.")
    .refine(
      (value) => !/[\s~^:?*[\\]|\.\.|@\{|^[/.-]|[/.]$|\.lock$/.test(value),
      "This is not a valid tag name.",
    ),
  /** The branch or commit a new tag is created from (empty for an existing tag). */
  ref: z.string().trim(),
  name: z.string().trim().max(255, "Titles can have at most 255 characters."),
  description: z
    .string()
    .refine(
      (text) => !markdownTooLong(text),
      "The release notes are too long.",
    ),
  released_at: z
    .string()
    .refine(
      (value) => !value || !Number.isNaN(new Date(value).getTime()),
      "Enter a valid release date.",
    ),
  milestones: z.array(z.string()),
  links: z
    .array(link)
    .max(MAX_LINKS, "A release can have at most 50 asset links.")
    .refine(
      (links) => new Set(links.map((l) => l.url.trim())).size === links.length,
      "Every asset link needs a different URL.",
    )
    .refine(
      (links) => new Set(links.map((l) => l.name.trim())).size === links.length,
      "Every asset link needs a different name.",
    ),
});
export type ReleaseForm = z.input<typeof releaseSchema>;

/** `datetime-local` text → ISO 8601, or undefined when empty. */
export const isoDate = (value: string) =>
  value ? new Date(value).toISOString() : undefined;

/** ISO 8601 → `datetime-local` text in the browser's time zone. */
export function localDate(value: string) {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  const pad = (n: number) => String(n).padStart(2, "0");
  return (
    String(date.getFullYear()) +
    "-" +
    pad(date.getMonth() + 1) +
    "-" +
    pad(date.getDate()) +
    "T" +
    pad(date.getHours()) +
    ":" +
    pad(date.getMinutes())
  );
}

/** The link changes for an existing release: create, update and delete calls. */
export function linkChanges(
  saved: ReleaseLink[],
  edited: { id?: number; name: string; url: string; link_type: string }[],
) {
  const kept = new Set(
    edited.map((l) => l.id).filter((id) => id !== undefined),
  );
  return {
    remove: saved.filter((l) => !kept.has(l.id)).map((l) => l.id),
    create: edited
      .filter((l) => l.id === undefined)
      .map(({ name, url, link_type }) => ({
        name: name.trim(),
        url: url.trim(),
        link_type,
      })),
    update: edited
      .filter((l) => {
        const before = saved.find((s) => s.id === l.id);
        return (
          !!before &&
          (before.name !== l.name.trim() ||
            before.url !== l.url.trim() ||
            before.link_type !== l.link_type)
        );
      })
      .map(({ id, name, url, link_type }) => ({
        id: id ?? 0,
        name: name.trim(),
        url: url.trim(),
        link_type,
      })),
  };
}

export const releaseLink = (
  project: { full_path: string },
  tag?: string,
  action?: string,
) =>
  "/" +
  project.full_path +
  "/-/releases" +
  (tag ? "/" + encodeURIComponent(tag) : "") +
  (action ? "/" + action : "");
