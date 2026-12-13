import { render, screen, fireEvent, cleanup } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { Shell } from "./shell";
import Login from "@/app/login/page";
import { Accept, Verify, safeNext, PasswordReset } from "@/features/auth/entry";
import { api, ApiFailure } from "@/lib/api/client";

vi.mock("next/navigation", () => ({ usePathname: () => "/login" }));
afterEach(() => {
  cleanup();
  sessionStorage.clear();
  vi.restoreAllMocks();
  history.replaceState(null, "", "/");
});

it("removes a reset link token from the address bar without sending it during page load", async () => {
  const post = vi.spyOn(api, "POST");
  const fragment =
    crypto.randomUUID().replaceAll("-", "") + crypto.randomUUID().slice(0, 11);
  history.replaceState(null, "", "/password/reset#" + fragment);
  render(<PasswordReset />);
  expect(await screen.findByLabelText("New password")).toBeDefined();
  expect(location.hash).toBe("");
  expect(document.body.textContent).not.toContain(fragment);
  expect(post).not.toHaveBeenCalled();
});

it("does not reveal whether a reset email belongs to a user", async () => {
  vi.spyOn(api, "POST").mockResolvedValue({
    response: new Response(null, { status: 204 }),
    data: undefined,
  });
  render(<PasswordReset />);
  fireEvent.change(await screen.findByLabelText("Email"), {
    target: { value: "unavailable@example.org" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Send reset link" }));
  expect(await screen.findByText(/If an account matches/)).toBeDefined();
});

it("collapses navigation and exposes the password sign-in form", () => {
  render(
    <Shell>
      <Login />
    </Shell>,
  );
  const toggle = screen.getByRole("button", { name: "Toggle sidebar" });
  fireEvent.click(toggle);
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(screen.getByLabelText("Password").matches(":disabled")).toBe(false);
  expect(screen.getByRole("heading").textContent).toBe("Sign in to BiGit");
});
it("rejects redirects outside the instance", () => {
  for (const next of [
    null,
    "https://example.org",
    "//example.org",
    "/\\example.org",
    "/%2fexample.org",
    "/\n/example.org",
  ])
    expect(safeNext(next)).toBe("/");
  expect(safeNext("/engineering/demo/-/settings/members")).toBe(
    "/engineering/demo/-/settings/members",
  );
});
it("does not reveal whether the username exists", async () => {
  const login = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(401));
  render(<Login />);
  fireEvent.change(screen.getByLabelText("Username or email"), {
    target: { value: "unavailable" },
  });
  fireEvent.change(screen.getByLabelText("Password"), {
    target: { value: crypto.randomUUID() },
  });
  fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /credentials or session/,
  );
  expect(login).toHaveBeenCalledTimes(1);
});
it("rejects a mismatched confirmation before accepting an invitation", async () => {
  const post = vi.spyOn(api, "POST");
  render(<Accept token={crypto.randomUUID()} />);
  for (const label of ["New password", "Confirm password"])
    fireEvent.change(screen.getByLabelText(label), {
      target: { value: crypto.randomUUID() },
    });
  fireEvent.click(screen.getByRole("button", { name: "Accept invitation" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /Passwords must match/,
  );
  expect(post).not.toHaveBeenCalled();
});
it("shows only registered passkeys for a passkey-only challenge", () => {
  sessionStorage.setItem("bigit:mfa-methods", "webauthn");
  render(<Verify />);
  expect(screen.getByRole("button", { name: "Use a passkey" })).toBeDefined();
  expect(screen.queryByLabelText("Authentication code")).toBeNull();
  expect(
    screen.queryByRole("button", { name: "Use a recovery code" }),
  ).toBeNull();
});
it("requires a six-digit code and clears the value when switching factors", async () => {
  const post = vi.spyOn(api, "POST");
  render(<Verify />);
  fireEvent.change(screen.getByLabelText("Authentication code"), {
    target: { value: "x" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Verify" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/six-digit/);
  expect(post).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Use a recovery code" }));
  expect(screen.getByLabelText<HTMLInputElement>("Recovery code").value).toBe(
    "",
  );
});
