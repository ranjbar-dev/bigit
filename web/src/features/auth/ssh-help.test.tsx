import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import { Shell } from "@/features/shell/shell";
import { Credentials } from "./credentials";
import { SshHelp } from "./ssh-help";

vi.mock("next/navigation", () => ({ usePathname: () => "/-/ssh-help" }));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
function fingerprint() {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return "SHA256:" + btoa(String.fromCharCode(...bytes)).replace(/=+$/, "");
}
it("verifies a full Ed25519 fingerprint locally without querying an account", async () => {
  const value = fingerprint();
  const get = vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response(),
    data: { fingerprint: value },
  });
  const post = vi.spyOn(api, "POST");
  render(
    <Shell>
      <SshHelp />
    </Shell>,
  );
  expect(
    (await screen.findByLabelText("Ed25519 fingerprint")).textContent,
  ).toBe(value);
  const input = screen.getByLabelText("Fingerprint from SSH");
  fireEvent.change(input, { target: { value: value.slice(0, -1) } });
  expect(screen.getByRole("status").textContent).toMatch(/Stop/);
  fireEvent.change(input, { target: { value: "  " + value + " " } });
  expect(screen.getByRole("status").textContent).toBe(
    "The fingerprints match.",
  );
  expect(get).toHaveBeenCalledExactlyOnceWith("/api/v1/ssh_host_key");
  expect(post).not.toHaveBeenCalled();
});
it("does not display malformed host data and offers a retry", async () => {
  const value = fingerprint();
  vi.spyOn(api, "GET")
    .mockResolvedValueOnce({
      response: new Response(),
      data: { fingerprint: "SHA256:invalid" },
    })
    .mockResolvedValueOnce({
      response: new Response(),
      data: { fingerprint: value },
    });
  render(
    <Shell>
      <SshHelp />
    </Shell>,
  );
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /Do not accept/,
  );
  expect(screen.queryByLabelText("Fingerprint from SSH")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Try again" }));
  expect(await screen.findByText(value)).toBeDefined();
});
it("links from SSH key settings to the verification page", () => {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity } },
  });
  client.setQueryData(["ssh"], { pages: [{ data: [] }], pageParams: [0] });
  render(
    <QueryClientProvider client={client}>
      <Credentials kind="ssh" />
    </QueryClientProvider>,
  );
  expect(
    screen
      .getByRole("link", { name: "Verify SSH host key" })
      .getAttribute("href"),
  ).toBe("/-/ssh-help");
});
