import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import { NotificationSettings } from "./notifications";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function page(data: unknown[]) {
  return { pages: [{ data, next: undefined }], pageParams: [0] };
}
function renderPage({
  groups = [],
  projects = [],
}: { groups?: unknown[]; projects?: unknown[] } = {}) {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  client.setQueryData(["group", "list"], page(groups));
  client.setQueryData(["project", "list"], page(projects));
  render(
    <QueryClientProvider client={client}>
      <NotificationSettings />
    </QueryClientProvider>,
  );
}
function level(value: string) {
  return { response: new Response(), data: { level: value } };
}

it("explains security mail, shows the stored global level and saves a new one", async () => {
  const get = vi.spyOn(api, "GET").mockResolvedValue(level("participating"));
  const put = vi.spyOn(api, "PUT").mockResolvedValue(level("watch"));
  renderPage();
  expect(screen.getByText(/Security notifications.*always sent/)).toBeDefined();
  const participate = await screen.findByRole<HTMLInputElement>("radio", {
    name: /Participate/,
  });
  expect(participate.checked).toBe(true);
  expect(get).toHaveBeenCalledWith("/api/v1/user/notification_settings");
  fireEvent.click(screen.getByRole("radio", { name: /Watch/ }));
  fireEvent.click(
    screen.getByRole("button", { name: "Save notification level" }),
  );
  await waitFor(() => {
    expect(put).toHaveBeenCalledWith("/api/v1/user/notification_settings", {
      body: { level: "watch" },
    });
  });
  await waitFor(() => {
    expect(
      screen.getByRole<HTMLInputElement>("radio", { name: /Watch/ }).checked,
    ).toBe(true);
  });
});

it("shows an empty state when the user has no memberships", async () => {
  vi.spyOn(api, "GET").mockResolvedValue(level("participating"));
  renderPage({
    projects: [{ id: 3, full_path: "pub/site", access_level: 0 }],
  });
  expect(
    await screen.findByText(/aren’t a member of any groups or projects/),
  ).toBeDefined();
  expect(screen.queryByLabelText("Group or project")).toBeNull();
});

it("overrides the level for a single project the user belongs to", async () => {
  const get = vi
    .spyOn(api, "GET")
    .mockResolvedValueOnce(level("participating"))
    .mockResolvedValueOnce(level("global"));
  const put = vi.spyOn(api, "PUT").mockResolvedValue(level("disabled"));
  renderPage({
    groups: [{ id: 5, full_path: "eng", access_level: 30 }],
    projects: [
      { id: 9, full_path: "eng/api", access_level: 40 },
      { id: 10, full_path: "pub/site", access_level: 0 },
    ],
  });
  const picker = screen.getByLabelText("Group or project");
  expect(
    Array.from(picker.querySelectorAll("option")).map((o) => o.textContent),
  ).toEqual(["Select a group or project", "eng", "eng/api"]);
  fireEvent.change(picker, { target: { value: "project:9" } });
  const select = await screen.findByLabelText<HTMLSelectElement>(
    "Notification level for eng/api",
  );
  expect(select.value).toBe("global");
  expect(get).toHaveBeenLastCalledWith("/api/v1/user/notification_settings", {
    params: { query: { source_type: "project", source_id: 9 } },
  });
  fireEvent.change(select, { target: { value: "disabled" } });
  fireEvent.click(
    screen.getByRole("button", { name: "Save level for eng/api" }),
  );
  await waitFor(() => {
    expect(put).toHaveBeenCalledWith("/api/v1/user/notification_settings", {
      body: { level: "disabled", source_type: "project", source_id: 9 },
    });
  });
});

it("offers a retry when the settings cannot be loaded", async () => {
  vi.spyOn(api, "GET")
    .mockResolvedValueOnce({
      response: new Response(null, { status: 500 }),
      data: undefined,
    })
    .mockResolvedValueOnce(level("mention"));
  renderPage();
  fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
  expect(
    (
      await screen.findByRole<HTMLInputElement>("radio", {
        name: /On mention/,
      })
    ).checked,
  ).toBe(true);
});
