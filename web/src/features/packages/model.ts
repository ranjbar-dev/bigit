import type { Models } from "@/lib/api/client";

export type Package = Models["Package"];
export type PackageDetail = Models["PackageDetail"];
export type PackageFile = Models["PackageFile"];

export const PACKAGE_TYPES = [
  ["npm", "npm"],
  ["cargo", "Cargo"],
  ["generic", "Generic"],
] as const;
export type PackageType = (typeof PACKAGE_TYPES)[number][0];

export const typeLabel = (type: string) =>
  PACKAGE_TYPES.find(([value]) => value === type)?.[1] ?? type;

export const STATUS_LABEL: Record<string, string> = {
  hidden: "Hidden",
  yanked: "Yanked",
};

/** The list filters in the URL (`?type=&search=`, GitLab's names). */
export function parsePackageFilters(params: URLSearchParams) {
  const type = params.get("type") ?? "";
  const search = (params.get("search") ?? "").trim().slice(0, 255);
  return {
    type: PACKAGE_TYPES.some(([value]) => value === type)
      ? (type as PackageType)
      : undefined,
    search: search || undefined,
  };
}

/**
 * Placeholder the snippets use for the token. Snippets never contain a real
 * credential: the reader exports their own token under this name.
 */
export const TOKEN_VARIABLE = "BIGIT_TOKEN";

export type Snippet = { label: string; code: string };

/** `host/path/` of a registry URL, for npm's `//host/path/:_authToken=` line. */
function npmAuthPrefix(url: string) {
  try {
    const parsed = new URL(url);
    return "//" + parsed.host + parsed.pathname.replace(/\/?$/, "/");
  } catch {
    return url.replace(/^https?:/, "");
  }
}

const shellQuote = (value: string) =>
  "'" + value.replaceAll("'", "'\\''") + "'";

/**
 * Install and setup snippets per package type (REGISTRY.md §2), built from
 * the server's `registry_url`. Tokens appear only as `${BIGIT_TOKEN}`.
 */
export function installSnippets(
  detail: Pick<
    PackageDetail,
    "package_type" | "name" | "version" | "registry_url" | "files"
  >,
): Snippet[] {
  const url = detail.registry_url;
  switch (detail.package_type) {
    case "npm": {
      const scope = detail.name.startsWith("@")
        ? detail.name.split("/")[0]
        : undefined;
      return [
        {
          label: "Install",
          code: "npm install " + detail.name + "@" + detail.version,
        },
        {
          label: ".npmrc",
          code:
            (scope
              ? scope + ":registry=" + url + "\n"
              : "registry=" + url + "\n") +
            npmAuthPrefix(url) +
            ":_authToken=${" +
            TOKEN_VARIABLE +
            "}",
        },
      ];
    }
    case "cargo": {
      return [
        {
          label: "~/.cargo/config.toml",
          code:
            "[registries.bigit]\n" +
            'index = "' +
            url +
            '"\n' +
            'credential-provider = "cargo:token"',
        },
        {
          label: "Token (shell)",
          code:
            'export CARGO_REGISTRIES_BIGIT_TOKEN="${' + TOKEN_VARIABLE + '}"',
        },
        {
          label: "Add the dependency",
          code:
            "cargo add " +
            detail.name +
            "@" +
            detail.version +
            " --registry bigit",
        },
      ];
    }
    case "generic": {
      const base = url.replace(/\/+$/, "");
      const at = (file: string) =>
        base +
        "/" +
        [detail.name, detail.version, file].map(encodeURIComponent).join("/");
      const first = detail.files[0]?.file_name ?? "file.tar.gz";
      return [
        {
          label: "Download (curl)",
          code: detail.files.length
            ? detail.files
                .slice(0, 5)
                .map(
                  (file) =>
                    'curl --fail --header "PRIVATE-TOKEN: ${' +
                    TOKEN_VARIABLE +
                    '}" --output ' +
                    shellQuote(file.file_name) +
                    " " +
                    shellQuote(at(file.file_name)),
                )
                .join("\n")
            : 'curl --fail --header "PRIVATE-TOKEN: ${' +
              TOKEN_VARIABLE +
              '}" --output ' +
              shellQuote(first) +
              " " +
              shellQuote(at(first)),
        },
        {
          label: "Upload a file (curl)",
          code:
            'curl --fail --header "PRIVATE-TOKEN: ${' +
            TOKEN_VARIABLE +
            '}" --upload-file ' +
            shellQuote(first) +
            " " +
            shellQuote(at(first)),
        },
        {
          label: "Upload from a CI/CD job",
          code:
            'curl --fail --header "JOB-TOKEN: ${CI_JOB_TOKEN}" --upload-file ' +
            shellQuote(first) +
            " " +
            shellQuote(at(first)),
        },
      ];
    }
    default:
      return [];
  }
}

/** Download URL of a package file (session cookie; attachment, nosniff). */
export const fileDownload = (project: number, pkg: number, file: number) =>
  "/api/v1/projects/" +
  String(project) +
  "/packages/" +
  String(pkg) +
  "/package_files/" +
  String(file) +
  "/download";

/** Cargo metadata fields shown on the package page (`metadata.info`). */
export function cargoInfo(metadata: unknown) {
  if (
    typeof metadata !== "object" ||
    metadata === null ||
    !("info" in metadata)
  )
    return [];
  const info = metadata.info;
  if (typeof info !== "object" || info === null) return [];
  const fields: [string, string][] = [];
  for (const key of [
    "description",
    "license",
    "homepage",
    "repository",
    "documentation",
  ] as const) {
    const value = (info as Record<string, unknown>)[key];
    if (typeof value === "string" && value) fields.push([key, value]);
  }
  return fields;
}

/** npm `package.json` fields shown on the package page. */
export function npmInfo(metadata: unknown) {
  if (typeof metadata !== "object" || metadata === null) return [];
  const fields: [string, string][] = [];
  for (const key of ["description", "license", "homepage"] as const) {
    const value = (metadata as Record<string, unknown>)[key];
    if (typeof value === "string" && value) fields.push([key, value]);
  }
  return fields;
}

/** Links only for `http(s)` URLs; anything else is shown as text. */
export function httpUrl(value: string) {
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:"
      ? url.href
      : undefined;
  } catch {
    return undefined;
  }
}
