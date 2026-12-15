import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, it, expect, vi } from "vitest";
import { AdminArea, policyFields } from "./area";
import { UsersList } from "./users/list";
import { auditFilter } from "./audit";
import { api, ApiFailure } from "@/lib/api/client";
import { PasskeyLogin } from "@/features/auth/passkeys";
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
it("requires reauthentication before querying the admin directory", async () => {
  const client = new QueryClient();
  client.setQueryData(["user"], { is_admin: true, id: 7 });
  const get = vi.spyOn(api, "GET");
  const post = vi.spyOn(api, "POST").mockRejectedValue(new ApiFailure(401));
  render(
    <QueryClientProvider client={client}>
      <AdminArea title="Users">
        <UsersList />
      </AdminArea>
    </QueryClientProvider>,
  );
  fireEvent.change(screen.getByLabelText("Current password"), {
    target: { value: crypto.randomUUID() },
  });
  fireEvent.click(screen.getByRole("button", { name: "Continue" }));
  expect(await screen.findByRole("alert")).toBeDefined();
  expect(post.mock.calls[0]?.[0]).toBe("/api/v1/auth/sudo");
  expect(get).not.toHaveBeenCalled();
});
it("does not render admin controls for non-administrators", () => {
  const client = new QueryClient();
  client.setQueryData(["user"], { is_admin: false, id: 7 });
  render(
    <QueryClientProvider client={client}>
      <AdminArea title="Users">
        <UsersList />
      </AdminArea>
    </QueryClientProvider>,
  );
  expect(screen.getByRole("heading", { name: "Page not found" })).toBeDefined();
  expect(screen.queryByLabelText("Current password")).toBeNull();
});
it("requires explicit enrollment policies and a grace period of 0 to 30 days", () => {
  expect(policyFields.parse({ require_2fa: "yes", grace_days: "0" })).toEqual({
    require_2fa: true,
    grace_days: 0,
  });
  for (const value of ["-1", "31", "1.2"])
    expect(
      policyFields.safeParse({ require_2fa: "no", grace_days: value }).success,
    ).toBe(false);
});
it("rejects reversed date ranges and converts local times to RFC 3339", () => {
  const fields = {
    actor: "2",
    action: " invite ",
    from: "2026-12-01T12:00",
    to: "2026-12-02T12:00",
  };
  expect(auditFilter.parse(fields)).toMatchObject({
    actor: 2,
    action: "invite",
    from: new Date(fields.from).toISOString(),
  });
  expect(
    auditFilter.safeParse({ ...fields, from: "2026-12-03T12:00" }).success,
  ).toBe(false);
});
it("does not start a passkey challenge on unsupported browsers", () => {
  vi.stubGlobal("PublicKeyCredential", undefined);
  const post = vi.spyOn(api, "POST");
  render(<PasskeyLogin label="Use a passkey" finish={vi.fn()} />);
  fireEvent.click(screen.getByRole("button"));
  expect(screen.getByRole("alert").textContent).toMatch(/supports passkeys/);
  expect(post).not.toHaveBeenCalled();
});
it("skips the password prompt while the session is re-authenticated", async () => {
  const client = new QueryClient();
  client.setQueryData(["user"], {
    is_admin: true,
    id: 7,
    sudo_expires_at: new Date(Date.now() + 9 * 60_000).toISOString(),
  });
  const post = vi.spyOn(api, "POST");
  render(
    <QueryClientProvider client={client}>
      <AdminArea title="Users">
        <p>Directory contents</p>
      </AdminArea>
    </QueryClientProvider>,
  );
  expect(await screen.findByText("Directory contents")).toBeDefined();
  expect(screen.queryByLabelText("Current password")).toBeNull();
  expect(post).not.toHaveBeenCalled();
});
it("asks again once re-authentication has expired", async () => {
  const client = new QueryClient();
  client.setQueryData(["user"], {
    is_admin: true,
    id: 7,
    sudo_expires_at: new Date(Date.now() - 1000).toISOString(),
  });
  render(
    <QueryClientProvider client={client}>
      <AdminArea title="Users">
        <p>Directory contents</p>
      </AdminArea>
    </QueryClientProvider>,
  );
  expect(await screen.findByLabelText("Current password")).toBeDefined();
  expect(screen.queryByText("Directory contents")).toBeNull();
});
