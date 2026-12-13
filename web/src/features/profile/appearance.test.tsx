import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import {
  formatDateTime,
  formatNumber,
  safeLocale,
} from "@/features/shared/format";
import { Appearance } from "./appearance";
import { ThemeSync, usePersistTheme } from "./theme";
import { makeUser } from "./testing";

const themes = vi.hoisted(() => ({ current: "light", setTheme: vi.fn() }));
vi.mock("next-themes", () => ({
  useTheme: () => ({
    theme: themes.current,
    resolvedTheme: themes.current,
    setTheme: themes.setTheme,
  }),
}));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  themes.setTheme.mockReset();
  themes.current = "light";
});

function cache(user?: Models["User"]) {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  if (user) client.setQueryData(["user"], user);
  return client;
}

it("formats dates and numbers with the preferred locale", () => {
  expect(formatNumber(1234567.5, "de-DE")).toBe("1.234.567,5");
  expect(formatNumber(1234567.5, "en-US")).toBe("1,234,567.5");
  expect(formatDateTime("2026-03-14T15:30:00Z", "ja-JP")).toMatch(/2026/);
  expect(formatDateTime("not a date", "en")).toBe("");
  expect(safeLocale("EN-gb")).toBe("en-GB");
  expect(safeLocale("not a locale!")).toBeUndefined();
});

it("saves the theme and locale to the profile and applies the theme", async () => {
  const saved = makeUser({ theme: "dark", locale: "de-DE" });
  const patch = vi
    .spyOn(api, "PATCH")
    .mockResolvedValue({ response: new Response(), data: saved });
  const client = cache(makeUser());
  render(
    <QueryClientProvider client={client}>
      <Appearance />
    </QueryClientProvider>,
  );
  expect(
    screen.getByRole<HTMLInputElement>("radio", { name: "Match system" })
      .checked,
  ).toBe(true);
  fireEvent.click(screen.getByRole("radio", { name: "Dark" }));
  fireEvent.change(screen.getByLabelText("Date and number format"), {
    target: { value: "de-DE" },
  });
  expect(screen.getByLabelText("Format preview").textContent).toContain(
    "1.234.567,89",
  );
  fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/user", {
      body: { theme: "dark", locale: "de-DE" },
    });
  });
  await waitFor(() => {
    expect(themes.setTheme).toHaveBeenCalledWith("dark");
  });
  expect(client.getQueryData(["user"])).toEqual(saved);
});

it("applies the theme stored on the account once it loads", () => {
  const { rerender } = render(<ThemeSync />);
  expect(themes.setTheme).not.toHaveBeenCalled();
  rerender(<ThemeSync user={makeUser({ theme: "dark" })} />);
  expect(themes.setTheme).toHaveBeenCalledExactlyOnceWith("dark");
  rerender(<ThemeSync user={makeUser({ theme: "dark" })} />);
  expect(themes.setTheme).toHaveBeenCalledTimes(1);
  rerender(<ThemeSync user={makeUser({ theme: "neon" })} />);
  expect(themes.setTheme).toHaveBeenCalledTimes(1);
});

function Toggle({ onDone }: { onDone: () => void }) {
  const persist = usePersistTheme();
  return (
    <button
      onClick={() => {
        void persist("dark").then(onDone);
      }}
    >
      Dark
    </button>
  );
}

it("persists quick theme switches except during impersonation", async () => {
  const patch = vi.spyOn(api, "PATCH").mockResolvedValue({
    response: new Response(),
    data: makeUser({ theme: "dark" }),
  });
  const done = vi.fn();
  const client = cache(makeUser());
  const { unmount } = render(
    <QueryClientProvider client={client}>
      <Toggle onDone={done} />
    </QueryClientProvider>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Dark" }));
  await waitFor(() => {
    expect(done).toHaveBeenCalledOnce();
  });
  expect(themes.setTheme).toHaveBeenCalledWith("dark");
  expect(patch).toHaveBeenCalledExactlyOnceWith("/api/v1/user", {
    body: { theme: "dark" },
  });
  expect(client.getQueryData<Models["User"]>(["user"])?.theme).toBe("dark");
  unmount();

  const impersonated = cache(makeUser({ impersonator_id: 1 }));
  render(
    <QueryClientProvider client={impersonated}>
      <Toggle onDone={done} />
    </QueryClientProvider>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Dark" }));
  await waitFor(() => {
    expect(done).toHaveBeenCalledTimes(2);
  });
  expect(patch).toHaveBeenCalledOnce();
});
