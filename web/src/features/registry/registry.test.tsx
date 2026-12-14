import type { ReactNode } from "react";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import type { Project } from "@/features/issues/model";
import { ScanBadge, SignatureStatus } from "./badges";
import {
  cleanupSchema,
  registryCommands,
  registryPermissions,
  registryRoute,
  regexProblem,
  scanBadge,
  shortDigest,
  signatureBadge,
  type ScanSummary,
} from "./model";
import { CleanupEditor } from "./settings";
import {
  safeReference,
  severityParam,
  VulnerabilityList,
} from "./vulnerabilities";

vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/container_registry",
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const project: Project = {
  id: 7,
  namespace_id: 2,
  access_level: 40,
  visibility: "private",
  archived: false,
  merge_method: "merge",
  squash_option: "default_off",
  only_allow_merge_if_all_discussions_are_resolved: false,
  reset_approvals_on_push: true,
  remove_source_branch_after_merge: false,
  default_branch: "main",
  full_path: "eng/web",
  name: "Web",
};

function wrap(children: ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const scan = (extra: Partial<ScanSummary>): ScanSummary => ({
  status: "done",
  critical: 0,
  high: 0,
  medium: 0,
  low: 0,
  unknown: 0,
  ...extra,
});

describe("scan badge", () => {
  const cases: [Partial<ScanSummary>, string, string][] = [
    [{ status: "not_scanned" }, "Not scanned", "neutral"],
    [{ status: "pending" }, "Scan pending", "pending"],
    [{ status: "scanning" }, "Scanning", "running"],
    [{ status: "done" }, "No vulnerabilities", "success"],
    [
      { status: "done", critical: 2, high: 1, low: 4 },
      "2 critical, 1 high, 4 low",
      "failed",
    ],
    [{ status: "done", high: 3 }, "3 high", "failed"],
    [
      { status: "done", medium: 5, unknown: 1 },
      "5 medium, 1 unknown",
      "warning",
    ],
    [{ status: "done", low: 1 }, "1 low", "neutral"],
    [{ status: "failed", error: "timeout" }, "Scan failed", "failed"],
    [{ status: "unsupported" }, "Not scannable", "neutral"],
    [{ status: "brand_new" }, "Scan brand new", "neutral"],
  ];
  it.each(cases)("maps %o", (summary, label, tone) => {
    const badge = scanBadge(scan(summary));
    expect(badge.label).toBe(label);
    expect(badge.tone).toBe(tone);
  });
  it("keeps the failure reason as detail", () => {
    expect(
      scanBadge(scan({ status: "failed", error: "registry unreachable" }))
        .detail,
    ).toBe("registry unreachable");
  });
  it("renders icon and text, never colour alone", () => {
    render(<ScanBadge scan={scan({ status: "done", critical: 1 })} />);
    const badge = screen.getByText("1 critical").parentElement;
    expect(badge?.dataset.tone).toBe("failed");
    expect(badge?.querySelector("svg")).not.toBeNull();
    expect(badge?.textContent).toContain("Vulnerability scan:");
  });
});

describe("signature badge", () => {
  it.each([
    [
      { status: "verified", key_name: "release" },
      "Verified · release",
      "success",
    ],
    [{ status: "verified" }, "Verified", "success"],
    [{ status: "unknown_key" }, "Signed – unknown key", "warning"],
    [{ status: "unsigned" }, "Unsigned", "neutral"],
    [{ status: "pending" }, "Signature not checked yet", "pending"],
    [{ status: "revoked_later" }, "revoked later", "neutral"],
  ] as [Models["SignatureBadge"], string, string][])(
    "maps %o",
    (signature, label, tone) => {
      const badge = signatureBadge(signature);
      expect(badge.label).toBe(label);
      expect(badge.tone).toBe(tone);
    },
  );
  it("names the trusted key", () => {
    render(
      <SignatureStatus signature={{ status: "verified", key_name: "ci" }} />,
    );
    expect(screen.getByText("Verified · ci")).toBeTruthy();
    expect(screen.getByText("Signature:")).toBeTruthy();
  });
});

describe("registry routes", () => {
  it.each([
    [["container_registry"], true],
    [["container_registry", "12"], true],
    [["container_registry", "12", "tags", "v1.2.3"], true],
    [["container_registry", "12", "tags", "..bad"], false],
    [["container_registry", "0"], false],
    [["container_registry", "12", "tags"], false],
    [["packages"], true],
    [["packages", "9"], true],
    [["packages", "x"], false],
    [["settings", "registry"], true],
    [["settings", "registry", "x"], false],
  ])("%j → %s", (route, ok) => {
    expect(registryRoute(route)).toBe(ok);
  });
  it("offers groups only the settings page", () => {
    expect(registryRoute(["settings", "registry"], true)).toBe(true);
    expect(registryRoute(["container_registry"], true)).toBe(false);
  });
});

describe("permissions and formatting", () => {
  it("follows the API roles", () => {
    expect(registryPermissions({ ...project, access_level: 20 })).toEqual({
      read: true,
      rescan: false,
      remove: false,
      settings: false,
    });
    expect(registryPermissions({ ...project, access_level: 30 }).rescan).toBe(
      true,
    );
    expect(registryPermissions({ ...project, access_level: 40 }).remove).toBe(
      true,
    );
    expect(registryPermissions({ ...project, archived: true }).remove).toBe(
      false,
    );
    expect(
      registryPermissions({
        ...project,
        access_level: 0,
        visibility: "internal",
      }).read,
    ).toBe(true);
  });
  it("shortens digests and builds token-based commands", () => {
    expect(shortDigest("sha256:0123456789abcdef0123")).toBe(
      "sha256:0123456789ab",
    );
    const commands = registryCommands(
      "registry.example",
      "registry.example/eng/web",
    );
    expect(commands.login).toBe("docker login registry.example");
    expect(Object.values(commands).join("\n")).not.toMatch(/password|-p /i);
  });
});

describe("vulnerability list", () => {
  function finding(
    id: string,
    severity: string,
    url?: string,
  ): Models["Vulnerability"] {
    return {
      vulnerability_id: id,
      package_name: "openssl",
      severity,
      installed_version: "1.0",
      fixed_version: severity === "LOW" ? null : "1.1",
      url,
      title: "Title " + id,
    };
  }
  it("filters by severity and pages with the cursor", async () => {
    const calls: Record<string, unknown>[] = [];
    vi.spyOn(api, "GET").mockImplementation(((
      _path: string,
      init: { params: { query: Record<string, unknown> } },
    ) => {
      const query = init.params.query;
      calls.push(query);
      const rows =
        query.cursor === 2
          ? [finding("CVE-3", "HIGH")]
          : [
              finding("CVE-1", "CRITICAL", "https://nvd.example/CVE-1"),
              finding("CVE-2", "HIGH", "javascript:alert(1)"),
            ];
      const headers: Record<string, string> = query.cursor
        ? {}
        : { "X-Next-Cursor": "2" };
      return Promise.resolve({
        response: new Response(null, { headers }),
        data: rows,
      });
    }) as never);
    render(
      wrap(<VulnerabilityList project={project} repository={3} tag="v1" />),
    );
    const link = await screen.findByRole("link", { name: /CVE-1/ });
    expect(link.getAttribute("href")).toBe("https://nvd.example/CVE-1");
    expect(link.getAttribute("rel")).toContain("noopener");
    // A non-https reference is shown as text, not a link.
    expect(screen.queryByRole("link", { name: /CVE-2/ })).toBeNull();
    expect(screen.getByText("CVE-2")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    await screen.findByText("CVE-3");
    expect(calls[1]).toMatchObject({ cursor: 2 });
    fireEvent.click(screen.getByRole("checkbox", { name: /Critical/ }));
    fireEvent.click(screen.getByRole("checkbox", { name: /High/ }));
    await waitFor(() => {
      expect(calls.some((query) => query.severity === "CRITICAL,HIGH")).toBe(
        true,
      );
    });
  });
  it("explains an empty filtered result", async () => {
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null),
      data: [],
    });
    render(
      wrap(<VulnerabilityList project={project} repository={3} tag="v1" />),
    );
    expect(
      await screen.findByText("No vulnerabilities were found."),
    ).toBeTruthy();
    fireEvent.click(screen.getByRole("checkbox", { name: /Low/ }));
    expect(
      await screen.findByText(
        "No vulnerabilities with the selected severities.",
      ),
    ).toBeTruthy();
  });
  it("builds the severity parameter", () => {
    expect(severityParam([])).toBeUndefined();
    expect(severityParam(["HIGH", "CRITICAL"])).toBe("CRITICAL,HIGH");
    expect(
      severityParam(["CRITICAL", "HIGH", "MEDIUM", "LOW", "UNKNOWN"]),
    ).toBeUndefined();
    expect(safeReference("http://x.example")).toBeUndefined();
    expect(safeReference("https://x.example/a")).toBe("https://x.example/a");
  });
});

describe("cleanup policy", () => {
  it("validates RE2 patterns", () => {
    expect(regexProblem("v.+")).toBeUndefined();
    expect(regexProblem("(?=v)")).toMatch(/Look-ahead/);
    expect(regexProblem("(a)\\1")).toMatch(/Back-references/);
    expect(regexProblem("([")).toMatch(/valid regular expression/);
    expect(regexProblem("a".repeat(256))).toMatch(/255/);
    const parsed = cleanupSchema.parse({
      enabled: true,
      cadence: "7d",
      keep_n: "10",
      older_than: "",
      name_regex: " .* ",
      name_regex_keep: "",
    });
    expect(parsed).toEqual({
      enabled: true,
      cadence: "7d",
      keep_n: 10,
      older_than: null,
      name_regex: ".*",
      name_regex_keep: null,
    });
    expect(
      cleanupSchema.safeParse({
        ...parsed,
        keep_n: "7",
        older_than: "",
        name_regex: "",
        name_regex_keep: "",
      }).success,
    ).toBe(false);
  });

  const policy: Models["CleanupPolicy"] = {
    enabled: false,
    cadence: "1d",
    keep_n: 10,
  };
  const format = {
    locale: "en",
    dateTime: (value: string | number | Date) => String(value),
    number: (value: number) => String(value),
    relative: () => "just now",
    date: (value: string) => value,
  };

  it("shows a regex error and runs a dry run with the parsed policy", async () => {
    const post = vi.spyOn(api, "POST").mockResolvedValue({
      response: new Response(null),
      data: {
        total: 3,
        tags: [
          {
            repository_id: 1,
            repository_path: "eng/web",
            name: "old-1",
            created_at: "2026-01-01T00:00:00Z",
          },
          {
            repository_id: 1,
            repository_path: "eng/web",
            name: "old-2",
            created_at: "2026-01-02T00:00:00Z",
          },
        ],
      },
    });
    const put = vi.spyOn(api, "PUT");
    render(
      wrap(
        <CleanupEditor
          project={project}
          policy={policy}
          hydrated
          onSaved={vi.fn()}
          format={format}
        />,
      ),
    );
    const remove = screen.getByRole("textbox", {
      name: /^Remove tags matching/,
    });
    fireEvent.change(remove, { target: { value: "(?!keep).*" } });
    fireEvent.click(screen.getByRole("button", { name: "Preview (dry run)" }));
    expect(
      await screen.findByText(/Look-ahead and look-behind are not supported/),
    ).toBeTruthy();
    expect(post).not.toHaveBeenCalled();
    fireEvent.change(remove, { target: { value: "old-.*" } });
    fireEvent.click(screen.getByRole("button", { name: "Preview (dry run)" }));
    const result = await screen.findByRole("region", {
      name: "Dry run result",
    });
    expect(
      within(result).getByText("3 tags would be removed now."),
    ).toBeTruthy();
    expect(within(result).getByText("eng/web:old-1")).toBeTruthy();
    expect(within(result).getByText("Showing the first 2 of 3.")).toBeTruthy();
    expect(post).toHaveBeenCalledWith(
      "/api/v1/projects/{id}/registry/cleanup_policy/dry_run",
      expect.objectContaining({
        body: {
          enabled: false,
          cadence: "1d",
          keep_n: 10,
          older_than: null,
          name_regex: "old-.*",
          name_regex_keep: null,
        },
      }),
    );
    expect(put).not.toHaveBeenCalled();
  });

  it("saves the policy", async () => {
    const saved = { ...policy, enabled: true };
    const put = vi.spyOn(api, "PUT").mockResolvedValue({
      response: new Response(null),
      data: saved,
    });
    const onSaved = vi.fn();
    render(
      wrap(
        <CleanupEditor
          project={project}
          policy={policy}
          hydrated
          onSaved={onSaved}
          format={format}
        />,
      ),
    );
    fireEvent.click(screen.getByRole("checkbox", { name: /Enabled/ }));
    fireEvent.click(
      screen.getByRole("button", { name: "Save cleanup policy" }),
    );
    await waitFor(() => {
      expect(onSaved).toHaveBeenCalledWith(saved);
    });
    expect(put.mock.calls[0][1]).toMatchObject({
      body: { enabled: true, cadence: "1d", keep_n: 10 },
    });
  });
});
