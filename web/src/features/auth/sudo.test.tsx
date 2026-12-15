import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { api, ApiFailure } from "@/lib/api/client";
import { makeUser } from "@/features/profile/testing";
import { AdminUsers } from "./security";
import { noticeSudoEnd } from "./sudo";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function respond(status: number) {
  return { response: new Response(null, { status }), data: undefined };
}

function renderInvite() {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  client.setQueryData(
    ["user"],
    makeUser({ is_admin: true, username: "chief" }),
  );
  // The account read after a confirmation does not report a window, so every test
  // starts outside sudo mode and shows the password field.
  vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response(),
    data: makeUser({ is_admin: true, username: "chief" }),
  });
  const view = render(
    <QueryClientProvider client={client}>
      <AdminUsers />
    </QueryClientProvider>,
  );
  fireEvent.change(screen.getByLabelText("Username"), {
    target: { value: "newbie" },
  });
  fireEvent.change(screen.getByLabelText("Name"), {
    target: { value: "New Person" },
  });
  fireEvent.change(screen.getByLabelText("Email"), {
    target: { value: "newbie@example.org" },
  });
  return view;
}

function submit(password: string) {
  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: password },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send invitation" }));
}

it.each([
  [
    new ApiFailure(
      401,
      "The password is incorrect.",
      undefined,
      "wrong_password",
    ),
    "Password confirmation failed: The password is incorrect.",
  ],
  [
    new ApiFailure(429, undefined, 1800, "account_locked"),
    "Password confirmation failed: Your account is locked after too many failed attempts. Try again in 30 minutes.",
  ],
  [
    new ApiFailure(429, "Too many attempts.", 720, "rate_limited"),
    "Password confirmation failed: Too many attempts. Try again in 12 minutes.",
  ],
  [
    new ApiFailure(401, undefined, undefined, "session_expired"),
    "Password confirmation failed: Your session has expired. Sign in again.",
  ],
  [
    new ApiFailure(401, undefined, undefined, "second_factor_required"),
    "Password confirmation failed: Enter your two-factor code to finish signing in.",
  ],
  [
    new ApiFailure(403, undefined, undefined, "csrf_failed"),
    "Password confirmation failed: Your session could not be verified. Reload the page and try again.",
  ],
])("says why the password step failed (%#)", async (failure, message) => {
  const post = vi.spyOn(api, "POST").mockRejectedValue(failure);
  renderInvite();
  submit("correct horse battery");
  expect((await screen.findByRole("alert")).textContent).toBe(message);
  expect(post).toHaveBeenCalledExactlyOnceWith("/api/v1/auth/sudo", {
    body: { password: "correct horse battery" },
  });
});

it("says when the password was confirmed but the invitation failed", async () => {
  const post = vi
    .spyOn(api, "POST")
    .mockResolvedValueOnce(respond(204))
    .mockRejectedValueOnce(
      new ApiFailure(403, undefined, undefined, "sudo_required"),
    );
  renderInvite();
  submit("correct horse battery");
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Your password was confirmed, but the change failed: Your password confirmation has expired. Enter your current password again.",
  );
  expect(post.mock.calls.map((call) => call[0])).toEqual([
    "/api/v1/auth/sudo",
    "/api/v1/admin/users",
  ]);
});

it("lets password managers pick this account and sends the password unchanged", async () => {
  const post = vi
    .spyOn(api, "POST")
    .mockResolvedValueOnce(respond(204))
    .mockResolvedValueOnce({
      response: new Response(null, { status: 200 }),
      data: makeUser({
        id: 9,
        username: "newbie",
        email: "newbie@example.org",
      }),
    });
  renderInvite();
  const username = screen.getByTestId<HTMLInputElement>("sudo-username");
  expect(username.autocomplete).toBe("username");
  expect(username.value).toBe("chief");
  expect(username.name).toBe("");
  const password = screen.getByLabelText<HTMLInputElement>("Current password");
  expect(password.autocomplete).toBe("current-password");
  // A double submit (a manager's Enter and a click) confirms once.
  submit("  pässwörd mit Leerzeichen  ");
  fireEvent.click(
    screen.getByRole("button", { name: /Send invitation|Please wait/ }),
  );
  expect((await screen.findByRole("status")).textContent).toMatch(
    /Invitation sent to newbie@example.org/,
  );
  expect(post.mock.calls).toEqual([
    [
      "/api/v1/auth/sudo",
      { body: { password: "  pässwörd mit Leerzeichen  " } },
    ],
    [
      "/api/v1/admin/users",
      {
        body: {
          username: "newbie",
          name: "New Person",
          email: "newbie@example.org",
        },
      },
    ],
  ]);
});

it("asks for the password again when the server ends sudo mode early", async () => {
  // The cached account claims a window; the server has already closed it.
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  const user = makeUser({
    is_admin: true,
    username: "chief",
    sudo_expires_at: new Date(Date.now() + 9 * 60_000).toISOString(),
  });
  client.setQueryData(["user"], user);
  vi.spyOn(api, "POST").mockRejectedValue(
    new ApiFailure(403, undefined, undefined, "sudo_required"),
  );
  render(
    <QueryClientProvider client={client}>
      <AdminUsers />
    </QueryClientProvider>,
  );
  expect(screen.queryByLabelText("Current password")).toBeNull();
  fireEvent.change(screen.getByLabelText("Username"), {
    target: { value: "newbie" },
  });
  fireEvent.change(screen.getByLabelText("Name"), {
    target: { value: "New Person" },
  });
  fireEvent.change(screen.getByLabelText("Email"), {
    target: { value: "newbie@example.org" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send invitation" }));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Your password confirmation has expired. Enter your current password again.",
  );
  // The API client hands every response to this check (an `openapi-fetch` middleware).
  await noticeSudoEnd(
    Response.json({ status: 403, code: "sudo_required" }, { status: 403 }),
  );
  await waitFor(() => {
    expect(screen.getByLabelText("Current password")).toBeDefined();
  });
  // The cached account still reports the refused window; it is not trusted again.
  client.setQueryData(["user"], { ...user });
  expect(screen.getByLabelText("Current password")).toBeDefined();
});
