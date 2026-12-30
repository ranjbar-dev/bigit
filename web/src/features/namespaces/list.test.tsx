import { cleanup, render, screen, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { Models } from "@/lib/api/client";
import { ResourceList } from "./list";
import { useLiveProjects } from "./live";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const project = (
  id: number,
  last_pipeline?: Models["LastPipeline"],
): Models["Project"] => ({
  id,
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
  full_path: "eng/p" + String(id),
  name: "p" + String(id),
  last_pipeline,
});

describe("project rows", () => {
  it("show the newest pipeline, with a spinner while it runs", () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <ResourceList
          items={[
            project(1, { id: 11, status: "running", warnings: false }),
            project(2, { id: 12, status: "success", warnings: false }),
            project(3, { id: 13, status: "success", warnings: true }),
            project(4),
          ]}
        />
      </QueryClientProvider>,
    );
    const rows = screen.getAllByRole("listitem");
    const icon = (row: number) =>
      within(rows[row]).queryByRole("link", { name: /^Pipeline: / });
    expect(icon(0)?.getAttribute("aria-label")).toBe("Pipeline: running");
    expect(icon(0)?.getAttribute("href")).toBe("/eng/p1/-/pipelines/11");
    expect(icon(0)?.querySelector("svg")?.getAttribute("class")).toContain(
      "animate-spin",
    );
    expect(icon(1)?.getAttribute("aria-label")).toBe("Pipeline: passed");
    expect(icon(1)?.querySelector("svg")?.getAttribute("class")).not.toContain(
      "animate-spin",
    );
    expect(icon(2)?.getAttribute("aria-label")).toBe("Pipeline: warning");
    expect(icon(3)).toBeNull();
    // The project's own link stays, and no link is nested in another.
    expect(
      within(rows[0]).getByRole("link", { name: "p1" }).getAttribute("href"),
    ).toBe("/eng/p1");
    expect(document.querySelector("a a")).toBeNull();
  });

  it("are read again while a pipeline runs and no stream delivers", () => {
    vi.useFakeTimers();
    const refetch = vi.fn(() => Promise.resolve());
    function List({ items }: { items: Models["Project"][] }) {
      useLiveProjects({ items, refetch });
      return null;
    }
    const client = new QueryClient();
    const list = (status: string) => (
      <QueryClientProvider client={client}>
        <List items={[project(1, { id: 11, status, warnings: false })]} />
      </QueryClientProvider>
    );
    const view = render(list("running"));
    act(() => {
      vi.advanceTimersByTime(5100);
    });
    expect(refetch).toHaveBeenCalledTimes(1);
    view.rerender(list("success"));
    act(() => {
      vi.advanceTimersByTime(20_000);
    });
    expect(refetch).toHaveBeenCalledTimes(1);
  });
});
