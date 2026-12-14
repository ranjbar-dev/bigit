import { describe, expect, it } from "vitest";
import {
  cargoInfo,
  httpUrl,
  installSnippets,
  npmInfo,
  parsePackageFilters,
  type PackageFile,
} from "./model";

const file = (name: string): PackageFile => ({
  id: 1,
  package_id: 2,
  file_name: name,
  size: 10,
  file_sha256: "ab".repeat(32),
  created_at: "2026-12-14T00:00:00Z",
});

/** Nothing that looks like a credential may appear in a snippet. */
function assertNoSecrets(text: string) {
  expect(text).not.toMatch(/bg[tjdpr]_[A-Za-z0-9]/);
  expect(text).not.toMatch(/glpat-|password/i);
  expect(text).toContain("${BIGIT_TOKEN}");
}

describe("install snippets", () => {
  it("npm: scoped registry and an auth line with a placeholder", () => {
    const snippets = installSnippets({
      package_type: "npm",
      name: "@team/widget",
      version: "1.2.3",
      registry_url: "https://git.example/api/v1/packages/npm/",
      files: [file("widget-1.2.3.tgz")],
    });
    expect(snippets.map((s) => s.label)).toEqual(["Install", ".npmrc"]);
    expect(snippets[0].code).toBe("npm install @team/widget@1.2.3");
    expect(snippets[1].code).toBe(
      "@team:registry=https://git.example/api/v1/packages/npm/\n" +
        "//git.example/api/v1/packages/npm/:_authToken=${BIGIT_TOKEN}",
    );
    assertNoSecrets(snippets.map((s) => s.code).join("\n"));
  });

  it("cargo: sparse index config, token variable and cargo add", () => {
    const snippets = installSnippets({
      package_type: "cargo",
      name: "fast_json",
      version: "0.4.0",
      registry_url:
        "sparse+https://git.example/api/v1/packages/cargo/team/index/",
      files: [],
    });
    const all = snippets.map((s) => s.code).join("\n");
    expect(all).toContain(
      'index = "sparse+https://git.example/api/v1/packages/cargo/team/index/"',
    );
    expect(all).toContain('credential-provider = "cargo:token"');
    expect(all).toContain("cargo add fast_json@0.4.0 --registry bigit");
    assertNoSecrets(all);
  });

  it("generic: encoded URLs and quoted file names", () => {
    const snippets = installSnippets({
      package_type: "generic",
      name: "tool",
      version: "1.0.0+build",
      registry_url: "https://git.example/api/v1/projects/42/packages/generic",
      files: [file("it's a tool.tar.gz")],
    });
    const download = snippets[0].code;
    expect(download).toContain(
      "'https://git.example/api/v1/projects/42/packages/generic/tool/1.0.0%2Bbuild/it'\\''s%20a%20tool.tar.gz'",
    );
    expect(download).toContain("--output 'it'\\''s a tool.tar.gz'");
    expect(
      snippets.find((s) => s.label === "Upload from a CI/CD job")?.code,
    ).toContain("JOB-TOKEN: ${CI_JOB_TOKEN}");
    assertNoSecrets(snippets.map((s) => s.code).join("\n"));
  });

  it("offers nothing for an unknown type", () => {
    expect(
      installSnippets({
        package_type: "maven",
        name: "x",
        version: "1",
        registry_url: "https://x",
        files: [],
      }),
    ).toEqual([]);
  });
});

describe("package helpers", () => {
  it("parses list filters", () => {
    expect(
      parsePackageFilters(new URLSearchParams("type=npm&search=%20web%20")),
    ).toEqual({
      type: "npm",
      search: "web",
    });
    expect(parsePackageFilters(new URLSearchParams("type=maven"))).toEqual({
      type: undefined,
      search: undefined,
    });
  });
  it("reads metadata safely", () => {
    expect(
      cargoInfo({
        info: {
          description: "Fast",
          homepage: "https://x.example",
          keywords: ["a"],
        },
      }),
    ).toEqual([
      ["description", "Fast"],
      ["homepage", "https://x.example"],
    ]);
    expect(cargoInfo(null)).toEqual([]);
    expect(npmInfo({ license: "MIT", description: 3 })).toEqual([
      ["license", "MIT"],
    ]);
    expect(httpUrl("javascript:alert(1)")).toBeUndefined();
    expect(httpUrl("https://x.example/")).toBe("https://x.example/");
  });
});
