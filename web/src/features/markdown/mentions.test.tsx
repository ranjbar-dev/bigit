import { useState } from "react";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "@/lib/api/client";
import { aiKeys } from "@/features/ai/api";
import { AI_KINDS } from "@/features/ai/model";
import { MarkdownEditor } from "./editor";
import { applyMention, mentionQuery } from "./mentions";
import { ProjectMarkdown } from "./tools";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("mention parsing", () => {
  it("finds the @name before the caret", () => {
    expect(mentionQuery("Hi @ad", 6)).toEqual({ start: 3, query: "ad" });
    expect(mentionQuery("@", 1)).toEqual({ start: 0, query: "" });
    expect(mentionQuery("(@bi", 4)).toEqual({ start: 1, query: "bi" });
    expect(mentionQuery("mail a@b", 8)).toBeNull();
    expect(mentionQuery("@ada done", 9)).toBeNull();
  });
  it("replaces the query with the username", () => {
    expect(applyMention("Hi @ad!", 3, 6, "ada")).toEqual({
      text: "Hi @ada !",
      caret: 8,
    });
  });
});

function Editor() {
  const [value, setValue] = useState("");
  return <MarkdownEditor label="Comment" value={value} onChange={setValue} />;
}

function mount(level: number, available: boolean) {
  vi.spyOn(api, "GET").mockResolvedValue({
    response: new Response("[]"),
    data: [
      { id: 9, username: "grace", name: "Grace Hopper", avatar_path: null },
    ],
  });
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, staleTime: Infinity } },
  });
  client.setQueryData(aiKeys.settings(7), {
    enabled: true,
    available,
    auto_review: false,
    backends: ["claude"],
    effective_backend: "claude",
    kinds: [...AI_KINDS],
  });
  render(
    <QueryClientProvider client={client}>
      <ProjectMarkdown
        project={7}
        access={{ access_level: level, archived: false }}
      >
        <Editor />
      </ProjectMarkdown>
    </QueryClientProvider>,
  );
  const box = screen.getByRole<HTMLTextAreaElement>("textbox", {
    name: "Comment",
  });
  box.focus();
  fireEvent.change(box, { target: { value: "@" } });
  box.setSelectionRange(1, 1);
  fireEvent.input(box);
  return box;
}

describe("mention suggestions", () => {
  it("suggests @bigit-bot first, with a hint, when AI is available", async () => {
    const box = mount(30, true);
    const options = await screen.findAllByRole("option");
    expect(options[0].textContent).toContain("@bigit-bot");
    expect(screen.getByText(/implement/).textContent).toContain(
      "@bigit-bot implement",
    );
    await waitFor(() => {
      expect(screen.getAllByRole("option")).toHaveLength(2);
    });
    expect(box.getAttribute("aria-expanded")).toBe("true");
    fireEvent.keyDown(box, { key: "ArrowDown" });
    fireEvent.keyDown(box, { key: "Enter" });
    expect(box.value).toBe("@grace ");
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("leaves the bot out for Reporters and when AI is unavailable", async () => {
    mount(20, true);
    const options = await screen.findAllByRole("option");
    expect(options.map((o) => o.textContent).join()).not.toContain("bigit-bot");
    cleanup();
    mount(40, false);
    const others = await screen.findAllByRole("option");
    expect(others.map((o) => o.textContent).join()).not.toContain("bigit-bot");
  });

  it("closes with Escape", async () => {
    const box = mount(30, false);
    await screen.findAllByRole("option");
    fireEvent.keyDown(box, { key: "Escape" });
    expect(screen.queryByRole("listbox")).toBeNull();
  });
});
