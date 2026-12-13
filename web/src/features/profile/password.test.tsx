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
import { ReadOnlySession } from "@/features/shared/form";
import { PasswordSettings, passwordSchema } from "./password";
import { makeUser } from "./testing";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function renderPage(
  user = makeUser(),
  { readOnly = false }: { readOnly?: boolean } = {},
) {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  client.setQueryData(["user"], user);
  render(
    <QueryClientProvider client={client}>
      <ReadOnlySession.Provider value={readOnly}>
        <PasswordSettings />
      </ReadOnlySession.Provider>
    </QueryClientProvider>,
  );
}
function respond(status: number) {
  return { response: new Response(null, { status }), data: undefined };
}
function input(label: string) {
  return screen.getByLabelText<HTMLInputElement>(label);
}
function fill(current: string, next: string, confirm = next) {
  fireEvent.change(input("Current password"), { target: { value: current } });
  fireEvent.change(input("New password"), { target: { value: next } });
  fireEvent.change(input("Password confirmation"), {
    target: { value: confirm },
  });
  fireEvent.click(screen.getByRole("button", { name: "Save password" }));
}

const NEXT = "a fresh long passphrase";

it("validates locally before calling the API", async () => {
  const put = vi.spyOn(api, "PUT");
  renderPage();
  fill("", "short");
  expect(await screen.findByText("Enter your current password.")).toBeDefined();
  expect(screen.getByText("Use at least 12 characters.")).toBeDefined();
  fill("old password here", NEXT, NEXT + "!");
  expect(await screen.findByText("Passwords must match.")).toBeDefined();
  fill(NEXT, NEXT);
  expect(
    await screen.findByText(
      "Choose a password that differs from your current one.",
    ),
  ).toBeDefined();
  expect(input("New password").getAttribute("aria-invalid")).toBe("true");
  expect(put).not.toHaveBeenCalled();
  expect(
    passwordSchema.safeParse({
      current_password: "x",
      new_password: "y".repeat(129),
      confirm: "y".repeat(129),
    }).success,
  ).toBe(false);
});

it("changes the password and clears every field", async () => {
  const put = vi.spyOn(api, "PUT").mockResolvedValue(respond(204));
  renderPage();
  fill("old password here", NEXT);
  expect((await screen.findByRole("status")).textContent).toMatch(
    /password was updated. Other sessions were signed out/,
  );
  expect(put).toHaveBeenCalledExactlyOnceWith("/api/v1/user/password", {
    body: { current_password: "old password here", new_password: NEXT },
  });
  for (const label of [
    "Current password",
    "New password",
    "Password confirmation",
  ])
    expect(input(label).value).toBe("");
});

it("reports a wrong current password on that field and clears it", async () => {
  vi.spyOn(api, "PUT").mockResolvedValue(respond(403));
  renderPage();
  fill("not my password", NEXT);
  expect(
    await screen.findByText("Your current password is incorrect."),
  ).toBeDefined();
  await waitFor(() => {
    expect(input("Current password").value).toBe("");
  });
  expect(input("Current password").getAttribute("aria-invalid")).toBe("true");
  expect(input("New password").value).toBe(NEXT);
  expect(screen.queryByRole("status")).toBeNull();
});

it("clears every field after a success that follows a rejection", async () => {
  const put = vi
    .spyOn(api, "PUT")
    .mockResolvedValueOnce(respond(403))
    .mockResolvedValueOnce(respond(204));
  renderPage();
  fill("not my password", NEXT);
  expect(
    await screen.findByText("Your current password is incorrect."),
  ).toBeDefined();
  fireEvent.change(input("Current password"), {
    target: { value: "old password here" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Save password" }));
  expect(await screen.findByText(/password was updated/)).toBeDefined();
  expect(put).toHaveBeenCalledTimes(2);
  for (const label of [
    "Current password",
    "New password",
    "Password confirmation",
  ])
    expect(input(label).value).toBe("");
});

it("explains a password rejected by the server policy", async () => {
  vi.spyOn(api, "PUT").mockResolvedValue(respond(400));
  renderPage();
  fill("old password here", "password1234");
  expect(
    await screen.findByText(/appear in a list of breached passwords/),
  ).toBeDefined();
  await waitFor(() => {
    expect(input("New password").value).toBe("");
  });
  expect(input("Password confirmation").value).toBe("");
});

it("shows rate limiting as a form error", async () => {
  vi.spyOn(api, "PUT").mockResolvedValue(respond(429));
  renderPage();
  fill("old password here", NEXT);
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /Too many attempts/,
  );
});

it("offers the reset-by-email link as a fallback", () => {
  renderPage();
  expect(
    screen
      .getByRole("link", { name: "I forgot my password" })
      .getAttribute("href"),
  ).toBe("/password/reset");
});

it("is read-only while impersonating", () => {
  const put = vi.spyOn(api, "PUT");
  renderPage(makeUser({ impersonator_id: 1 }), { readOnly: true });
  expect(screen.getByRole("note").textContent).toMatch(/read-only/);
  expect(screen.queryByLabelText("Current password")).toBeNull();
  expect(put).not.toHaveBeenCalled();
});

it("sends users who must enroll in 2FA to the Security page", () => {
  renderPage(makeUser({ enrollment_required: true }));
  expect(screen.getByRole("note").textContent).toMatch(
    /two-factor authentication/,
  );
  expect(
    screen.getByRole("link", { name: "Go to Security" }).getAttribute("href"),
  ).toBe("/-/profile/security");
  expect(screen.queryByLabelText("Current password")).toBeNull();
});
