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
import { AccountSettings, takeConfirmationToken } from "./account";
import { makeUser } from "./testing";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  history.replaceState(null, "", "/");
});

function renderPage() {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  client.setQueryData(["user"], makeUser());
  vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response(),
    data: makeUser({ email: "new@example.org" }),
  });
  render(
    <QueryClientProvider client={client}>
      <AccountSettings />
    </QueryClientProvider>,
  );
}
function token() {
  return crypto.randomUUID().replaceAll("-", "") + "_x-Y";
}
function respond(status: number) {
  return { response: new Response(null, { status }), data: undefined };
}

it("removes the confirmation token from the address bar", () => {
  const value = token();
  history.replaceState(
    null,
    "",
    "/-/profile/account?tab=1#confirm_email=" + value,
  );
  expect(takeConfirmationToken()).toBe(value);
  expect(location.hash).toBe("");
  expect(location.pathname + location.search).toBe("/-/profile/account?tab=1");
  expect(takeConfirmationToken()).toBeUndefined();
});

it("confirms an email change from the link fragment exactly once", async () => {
  const value = token();
  history.replaceState(null, "", "/-/profile/account#confirm_email=" + value);
  const post = vi.spyOn(api, "POST").mockResolvedValue(respond(204));
  renderPage();
  expect(location.hash).toBe("");
  expect(document.body.textContent).not.toContain(value);
  expect(
    await screen.findByText("Your email address has been updated."),
  ).toBeDefined();
  expect(post).toHaveBeenCalledExactlyOnceWith("/api/v1/user/email/confirm", {
    body: { token: value },
  });
  await waitFor(() => {
    expect(screen.getByText("new@example.org")).toBeDefined();
  });
});

it("confirms a link opened while the account page is already showing", async () => {
  const post = vi.spyOn(api, "POST").mockResolvedValue(respond(204));
  renderPage();
  expect(post).not.toHaveBeenCalled();
  const value = token();
  location.hash = "confirm_email=" + value;
  window.dispatchEvent(new HashChangeEvent("hashchange"));
  expect(
    await screen.findByText("Your email address has been updated."),
  ).toBeDefined();
  expect(location.hash).toBe("");
  expect(post).toHaveBeenCalledExactlyOnceWith("/api/v1/user/email/confirm", {
    body: { token: value },
  });
});

it("explains a rejected or expired confirmation link", async () => {
  history.replaceState(null, "", "/-/profile/account#confirm_email=" + token());
  vi.spyOn(api, "POST").mockResolvedValue(respond(404));
  renderPage();
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /invalid or has expired/,
  );
});

it("does not send a malformed confirmation token", async () => {
  history.replaceState(null, "", "/-/profile/account#confirm_email=<script>");
  const post = vi.spyOn(api, "POST");
  renderPage();
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /invalid or has expired/,
  );
  expect(location.hash).toBe("");
  expect(post).not.toHaveBeenCalled();
});

it("reauthenticates before requesting an email change", async () => {
  const post = vi.spyOn(api, "POST").mockResolvedValue(respond(204));
  renderPage();
  expect(screen.getByText("ada@example.org")).toBeDefined();
  fireEvent.change(screen.getByLabelText("New email"), {
    target: { value: "new@example.org" },
  });
  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: "correct horse" },
  });
  fireEvent.click(
    screen.getByRole("button", { name: "Send confirmation link" }),
  );
  expect((await screen.findByRole("status")).textContent).toMatch(
    /Check your new inbox/,
  );
  expect(post.mock.calls).toEqual([
    ["/api/v1/auth/sudo", { body: { password: "correct horse" } }],
    ["/api/v1/user/email", { body: { email: "new@example.org" } }],
  ]);
});

it("does not reveal whether another account uses the address", async () => {
  vi.spyOn(api, "POST")
    .mockResolvedValueOnce(respond(204))
    .mockResolvedValueOnce(respond(409));
  renderPage();
  fireEvent.change(screen.getByLabelText("New email"), {
    target: { value: "taken@example.org" },
  });
  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: "correct horse" },
  });
  fireEvent.click(
    screen.getByRole("button", { name: "Send confirmation link" }),
  );
  expect((await screen.findByRole("status")).textContent).toMatch(
    /If taken@example.org can be used/,
  );
  expect(screen.queryByRole("alert")).toBeNull();
});

it("rejects an invalid address and a failed reauthentication", async () => {
  const post = vi.spyOn(api, "POST").mockResolvedValue(respond(401));
  renderPage();
  const email = screen.getByLabelText<HTMLInputElement>("New email");
  fireEvent.change(email, { target: { value: "not-an-email" } });
  if (email.form) fireEvent.submit(email.form);
  expect((await screen.findByRole("alert")).textContent).toMatch(/valid email/);
  expect(post).not.toHaveBeenCalled();
  fireEvent.change(email, { target: { value: "new@example.org" } });
  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: "wrong" },
  });
  if (email.form) fireEvent.submit(email.form);
  await waitFor(() => {
    expect(screen.getByRole("alert").textContent).toMatch(/credentials/);
  });
  expect(post).toHaveBeenCalledExactlyOnceWith("/api/v1/auth/sudo", {
    body: { password: "wrong" },
  });
});

it("links to password and security management", () => {
  renderPage();
  expect(
    screen.getByRole("link", { name: "Change password" }).getAttribute("href"),
  ).toBe("/-/profile/password");
  expect(
    screen
      .getByRole("link", { name: "I forgot my password" })
      .getAttribute("href"),
  ).toBe("/password/reset");
  expect(
    screen.getByRole("link", { name: "Security" }).getAttribute("href"),
  ).toBe("/-/profile/security");
});
