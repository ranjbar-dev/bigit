import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { botFields, TelegramBot } from "@/features/admin/telegram";
import { api } from "@/lib/api/client";
import { eventGroups, TelegramSettings } from "./telegram";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const available_events = [
  { key: "push", group: "Repository", label: "Commits pushed to a branch" },
  { key: "job_started", group: "Jobs", label: "Job started" },
  { key: "job_failed", group: "Jobs", label: "Job failed" },
];
const account = {
  username: "ann",
  name: "Ann",
  connected_at: "2026-12-18T10:00:00Z",
  reachable: true,
  events: ["push", "job_failed"],
  scope: "own",
};
function reply(data?: unknown) {
  return { response: new Response(), data } as never;
}
function show(page: React.ReactNode) {
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      {page}
    </QueryClientProvider>,
  );
}

it("says when the administrator has not set up a bot", async () => {
  vi.spyOn(api, "GET").mockResolvedValue(
    reply({ bot_username: null, account: null, available_events }),
  );
  show(<TelegramSettings />);
  expect(await screen.findByText(/aren’t set up/)).toBeDefined();
  expect(screen.queryByRole("button")).toBeNull();
});

it("creates a personal link to connect", async () => {
  vi.spyOn(api, "GET").mockResolvedValue(
    reply({ bot_username: "bigit_bot", account: null, available_events }),
  );
  const url = "https://t.me/bigit_bot?start=abc";
  vi.spyOn(api, "POST").mockResolvedValue(
    reply({ url, expires_at: "2026-12-18T10:10:00Z" }),
  );
  show(<TelegramSettings />);
  fireEvent.click(
    await screen.findByRole("button", { name: "Connect Telegram" }),
  );
  const link = await screen.findByRole<HTMLAnchorElement>("link", {
    name: "Open Telegram",
  });
  expect(link.href).toBe(url);
  expect(link.rel).toContain("noopener");
});

it("lists every event under its heading and saves the choices", async () => {
  vi.spyOn(api, "GET").mockResolvedValue(
    reply({ bot_username: "bigit_bot", account, available_events }),
  );
  const put = vi
    .spyOn(api, "PUT")
    .mockResolvedValue(
      reply({ bot_username: "bigit_bot", account, available_events }),
    );
  show(<TelegramSettings />);
  const push = await screen.findByRole<HTMLInputElement>("checkbox", {
    name: "Commits pushed to a branch",
  });
  expect(push.checked).toBe(true);
  expect(screen.getByText(/@ann/)).toBeDefined();
  fireEvent.click(push);
  fireEvent.click(screen.getByRole("button", { name: "Turn on all: Jobs" }));
  fireEvent.click(
    screen.getByRole("radio", { name: /Everything in my projects/ }),
  );
  fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
  await waitFor(() => {
    expect(put).toHaveBeenCalledWith("/api/v1/user/telegram", {
      body: { events: ["job_failed", "job_started"], scope: "projects" },
    });
  });
});

it("offers to connect again when the chat is unreachable", async () => {
  vi.spyOn(api, "GET").mockResolvedValue(
    reply({
      bot_username: "bigit_bot",
      account: { ...account, reachable: false },
      available_events,
    }),
  );
  show(<TelegramSettings />);
  expect(await screen.findByText("Connect again")).toBeDefined();
  expect(
    screen.queryByRole("button", { name: "Send a test message" }),
  ).toBeNull();
});

it("groups events in order", () => {
  expect(eventGroups(available_events).map(([group]) => group)).toEqual([
    "Repository",
    "Jobs",
  ]);
});

it("checks the bot token and shows the saved bot", async () => {
  const token = "123456789:" + "A".repeat(35);
  expect(botFields.parse({ token: " " + token + " " })).toEqual({ token });
  expect(botFields.safeParse({ token: "nope" }).success).toBe(false);
  vi.spyOn(api, "GET").mockResolvedValue(
    reply({ username: null, connected_accounts: 0 }),
  );
  const put = vi
    .spyOn(api, "PUT")
    .mockResolvedValue(reply({ username: "bigit_bot", connected_accounts: 0 }));
  show(<TelegramBot />);
  fireEvent.change(await screen.findByLabelText("Bot token"), {
    target: { value: token },
  });
  fireEvent.click(screen.getByRole("button", { name: "Add bot" }));
  expect(await screen.findByText("@bigit_bot")).toBeDefined();
  expect(put).toHaveBeenCalledWith("/api/v1/admin/telegram", {
    body: { token },
  });
});
