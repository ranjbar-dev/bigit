import type { ReactNode } from "react";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import {
  allowlistNote,
  hookBody,
  hookDraft,
  hookStatus,
  urlProblem,
  validateHook,
  webhooksRoute,
  type Hook,
} from "./model";
import { allowlistProblem, parseAllowlist } from "./outbound";
import { DeliveryDetail, HookForm, ResponseBody } from "./pages";

vi.mock("next/navigation", () => ({
  usePathname: () => "/eng/web/-/settings/webhooks",
  useSearchParams: () => new URLSearchParams(),
  useRouter: () => ({ push: vi.fn(), replace: vi.fn() }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function wrap(children: ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const scope = { kind: "project" as const, id: 7, full_path: "eng/web" };

const hook: Hook = {
  id: 3,
  url: "https://hooks.example/in",
  name: "CI bridge",
  description: "",
  push_events: true,
  tag_push_events: false,
  issues_events: true,
  confidential_issues_events: false,
  merge_requests_events: false,
  note_events: false,
  confidential_note_events: false,
  pipeline_events: false,
  job_events: false,
  push_events_branch_filter: "",
  branch_filter_strategy: "all_branches",
  active: true,
  alert_status: "executable",
  recent_failures: 0,
  created_at: "2026-12-14T00:00:00Z",
  updated_at: "2026-12-14T00:00:00Z",
  project_id: 7,
};

describe("URL validation (mirrors the server)", () => {
  it.each([
    ["", "Enter a URL."],
    ["ftp://x.example", "Use an https:// URL"],
    ["hooks.example/in", "Use an https:// URL"],
    ["https://user:pw@hooks.example", "Remove the user name"],
    ["https://bücher.example", "non-ASCII"],
    ["https://a b.example", "spaces"],
    ["https://hooks.example:0/x", "Port 0"],
    ["https://0x7f.1/", "canonical"],
    ["https://" + "a".repeat(2050) + ".example", "2048"],
  ])("refuses %s", (url, message) => {
    expect(urlProblem(url)).toContain(message);
  });
  it("accepts public https and local http (the allowlist decides)", () => {
    expect(urlProblem("https://hooks.example/in?x=1#frag")).toBeUndefined();
    expect(urlProblem("http://host.docker.internal:8090/hook")).toBeUndefined();
    expect(urlProblem("https://[::1]:8443/")).toBeUndefined();
  });
  it("warns about destinations that need the allowlist", () => {
    expect(allowlistNote("https://hooks.example/in")).toBeUndefined();
    expect(allowlistNote("http://hooks.example/in")).toContain("plain http");
    expect(allowlistNote("https://10.1.2.3/")).toContain("local or private");
    expect(allowlistNote("https://localhost/")).toContain("local or private");
    expect(allowlistNote("https://hooks.example:22/")).toContain("port 22");
  });
});

describe("hook form model", () => {
  it("requires an 8 to 256 character token without control characters", () => {
    const draft = { ...hookDraft(), url: "https://hooks.example" };
    expect(validateHook({ ...draft, token: "short" }, false).token).toMatch(
      /8 to 256/,
    );
    expect(
      validateHook({ ...draft, token: "a".repeat(257) }, false).token,
    ).toMatch(/8 to 256/);
    expect(
      validateHook({ ...draft, token: "secret\nvalue" }, false).token,
    ).toMatch(/control/);
    expect(validateHook({ ...draft, token: "long-enough" }, false)).toEqual({});
  });
  it("needs a branch pattern unless all branches are selected", () => {
    const draft = {
      ...hookDraft(hook),
      branch_filter_strategy: "regex" as const,
    };
    expect(validateHook(draft, true).push_events_branch_filter).toMatch(
      /Enter a branch/,
    );
    expect(
      validateHook({ ...draft, push_events_branch_filter: "([" }, true)
        .push_events_branch_filter,
    ).toMatch(/valid regular expression/);
  });
  it("sends the token only when it was replaced", () => {
    expect(hookBody(hookDraft(hook), true)).not.toHaveProperty("token");
    expect(
      hookBody(
        { ...hookDraft(hook), replaceToken: true, token: "new-secret" },
        true,
      ),
    ).toHaveProperty("token", "new-secret");
  });
  it("describes the alert status", () => {
    const time = (value: string) => "at " + value;
    expect(hookStatus(hook, time).label).toBe("Executable");
    expect(hookStatus({ ...hook, active: false }, time).label).toBe("Inactive");
    const paused = hookStatus(
      {
        ...hook,
        alert_status: "temporarily_disabled",
        recent_failures: 4,
        disabled_until: "T",
      },
      time,
    );
    expect(paused.label).toBe("Temporarily disabled");
    expect(paused.detail).toContain(
      "4 consecutive failed deliveries until at T",
    );
    expect(
      hookStatus(
        { ...hook, alert_status: "disabled", recent_failures: 40 },
        time,
      ).detail,
    ).toContain("Save the webhook");
  });
  it("checks webhook routes and allowlist entries", () => {
    expect(webhooksRoute(["settings", "webhooks"])).toBe(true);
    expect(webhooksRoute(["settings", "webhooks", "3"])).toBe(true);
    expect(webhooksRoute(["settings", "webhooks", "3", "hook_logs", "9"])).toBe(
      true,
    );
    expect(webhooksRoute(["settings", "webhooks", "x"])).toBe(false);
    expect(
      parseAllowlist(" 10.0.0.5\n\nhooks.internal:8080\n10.0.0.5\r\n"),
    ).toEqual(["10.0.0.5", "hooks.internal:8080"]);
    expect(allowlistProblem(["http://x"])).toMatch(/not a host/);
    expect(
      allowlistProblem(Array.from({ length: 1001 }, (_, i) => "h" + String(i))),
    ).toMatch(/1000/);
  });
});

describe("hook form", () => {
  it("keeps the secret write-only when editing", async () => {
    const patch = vi
      .spyOn(api, "PATCH")
      .mockResolvedValue({ response: new Response(null), data: hook });
    render(wrap(<HookForm scope={scope} hook={hook} onSaved={vi.fn()} />));
    expect(screen.getByLabelText("Secret token hidden").textContent).toBe(
      "•••••",
    );
    expect(document.querySelector('input[type="password"]')).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => {
      expect(patch).toHaveBeenCalled();
    });
    const body = (patch.mock.calls[0][1] as { body: Record<string, unknown> })
      .body;
    expect(body).not.toHaveProperty("token");
    expect(body).toMatchObject({
      url: hook.url,
      push_events: true,
      issues_events: true,
    });

    fireEvent.click(
      screen.getByRole("button", { name: "Replace secret token" }),
    );
    const input = document.querySelector<HTMLInputElement>(
      'input[type="password"]',
    );
    expect(input?.value).toBe("");
    fireEvent.change(input as HTMLInputElement, {
      target: { value: "rotated-secret" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save changes" }));
    await waitFor(() => {
      expect(patch).toHaveBeenCalledTimes(2);
    });
    expect(
      (patch.mock.calls[1][1] as { body: Record<string, unknown> }).body.token,
    ).toBe("rotated-secret");
  });

  it("validates before creating", async () => {
    const post = vi.spyOn(api, "POST");
    render(wrap(<HookForm scope={scope} onSaved={vi.fn()} />));
    fireEvent.change(screen.getByRole("textbox", { name: /^URL/ }), {
      target: { value: "ftp://x" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Add webhook" }));
    expect(await screen.findByText(/Use an https:\/\/ URL/)).toBeTruthy();
    expect(
      screen.getByText(/Enter a secret token of 8 to 256 characters/),
    ).toBeTruthy();
    expect(post).not.toHaveBeenCalled();
  });
});

describe("delivery detail", () => {
  it("shows hostile bodies and headers as inert text", async () => {
    const hostile =
      '<img src=x onerror="alert(1)"><script>window.pwned=1</script><a href="javascript:alert(2)">x</a>';
    const detail: Models["HookDeliveryDetail"] = {
      id: 9,
      hook_id: 3,
      delivery_uuid: "0b5c1d1e-0000-4000-8000-000000000000",
      event: "push_events",
      event_name: "Push Hook",
      trigger: "test",
      attempt: 1,
      status: "failed",
      url: "https://hooks.example/in",
      response_status: 500,
      duration_ms: 42,
      created_at: "2026-12-14T00:00:00Z",
      error_class: "http_status",
      request_headers: {
        "X-BiGit-Signature": "[REDACTED]",
        "X-Evil": hostile,
      } as never,
      request_body: hostile,
      response_headers: { "content-type": "text/html" } as never,
      response_body: hostile,
    };
    vi.spyOn(api, "GET").mockResolvedValue({
      response: new Response(null),
      data: detail,
    });
    render(wrap(<DeliveryDetail scope={scope} hook={3} id={9} />));
    const body = await screen.findByLabelText("Request body");
    expect(body.textContent).toBe(hostile);
    expect(screen.getByLabelText("Response body").textContent).toBe(hostile);
    expect(
      document.querySelector("img, script, a[href^='javascript']"),
    ).toBeNull();
    expect(screen.getByText("[REDACTED]")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Redeliver" })).toBeTruthy();
  });

  it("explains a response body the API did not store", () => {
    // An internal destination: answered, but the API returns no body.
    render(
      <ResponseBody
        delivery={{
          status: "succeeded",
          response_status: 200,
          response_body: null,
        }}
      />,
    );
    expect(screen.queryByLabelText("Response body")).toBeNull();
    expect(screen.getByText(/^Not stored\./).textContent).toMatch(
      /internal destination .*outbound allowlist/,
    );
    cleanup();
    render(
      <ResponseBody delivery={{ status: "failed", response_status: null }} />,
    );
    expect(screen.getByText("No response was received.")).toBeTruthy();
    cleanup();
    render(
      <ResponseBody delivery={{ status: "pending", response_status: null }} />,
    );
    expect(screen.getByText("Waiting for the response.")).toBeTruthy();
    cleanup();
    // A stored but empty body is still shown as empty.
    render(
      <ResponseBody
        delivery={{
          status: "succeeded",
          response_status: 204,
          response_body: "",
        }}
      />,
    );
    expect(screen.getByText("Empty")).toBeTruthy();
    expect(screen.queryByText(/^Not stored/)).toBeNull();
  });
});
