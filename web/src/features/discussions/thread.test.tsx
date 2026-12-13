import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, expect, it, vi } from "vitest";
import type { Models } from "@/lib/api/client";
import { CommentForm, Discussions, type NotesApi } from "./thread";

vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const ada = { id: 4, username: "ada", name: "Ada Lovelace" };
const bob = { id: 5, username: "bob", name: "Bob Ross" };
function note(
  id: number,
  author: Models["UserRef"],
  body: string,
  extra: Partial<Models["Note"]> = {},
): Models["Note"] {
  return {
    id,
    discussion_id: 1,
    author,
    body,
    body_html: "<p>" + body + "</p>",
    award_emoji: [],
    created_at: "2026-12-0" + String(id) + "T10:00:00Z",
    updated_at: "2026-12-0" + String(id) + "T10:00:00Z",
    system: false,
    ...extra,
  };
}
function discussions(): Models["Discussion"][] {
  return [
    {
      id: 1,
      individual_note: false,
      resolvable: true,
      resolved: false,
      notes: [note(1, bob, "Is this a regression?"), note(2, ada, "Yes.")],
    },
    {
      id: 2,
      individual_note: true,
      resolvable: false,
      resolved: false,
      notes: [
        note(3, bob, "added ~bug label", {
          system: true,
          system_action: "label",
        }),
      ],
    },
  ];
}
function fakeApi() {
  return {
    key: ["discussions", "test"],
    list: vi.fn(() => Promise.resolve(discussions())),
    create: vi.fn(() => Promise.resolve({})),
    reply: vi.fn(() => Promise.resolve({})),
    update: vi.fn(() => Promise.resolve({})),
    remove: vi.fn(() => Promise.resolve()),
    resolve: vi.fn((): Promise<unknown> => Promise.resolve({})),
    reactions: (id: number) => ({
      key: ["reactions", id],
      list: () => Promise.resolve([]),
      add: () => Promise.resolve(),
      remove: () => Promise.resolve(),
    }),
  } satisfies NotesApi;
}
function mount(api: NotesApi, moderate: (author: number) => boolean) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <Discussions
        api={api}
        me={ada}
        can={{ comment: true, resolve: true, moderate }}
      />
      <CommentForm
        api={api}
        stateAction={{
          label: "Close issue",
          withComment: "Comment & close issue",
          run: vi.fn(() => Promise.resolve()),
        }}
      />
    </QueryClientProvider>,
  );
}

it("renders threads and system notes, and replies to a thread", async () => {
  const api = fakeApi();
  mount(api, (author) => author === ada.id);
  const thread = await screen.findByRole("list", { name: "Thread" });
  expect(within(thread).getByText("Is this a regression?")).toBeDefined();
  expect(screen.getByText("added ~bug label")).toBeDefined();
  expect(document.getElementById("note_3")).not.toBeNull();
  fireEvent.click(within(thread).getByRole("button", { name: "Reply…" }));
  fireEvent.change(within(thread).getByLabelText("Reply"), {
    target: { value: "Fixed in !4" },
  });
  fireEvent.click(within(thread).getByRole("button", { name: "Reply" }));
  await waitFor(() => {
    expect(api.reply).toHaveBeenCalledWith(1, "Fixed in !4");
  });
  await waitFor(() => {
    expect(api.list).toHaveBeenCalledTimes(2);
  });
});

it("edits only notes the viewer may moderate", async () => {
  const api = fakeApi();
  mount(api, (author) => author === ada.id);
  const mine = await screen.findByRole("article", {
    name: "Comment by Ada Lovelace",
  });
  const theirs = screen.getByRole("article", { name: "Comment by Bob Ross" });
  expect(
    within(theirs).queryByRole("button", { name: "Comment actions" }),
  ).toBeNull();
  fireEvent.pointerDown(
    within(mine).getByRole("button", { name: "Comment actions" }),
    {
      button: 0,
      ctrlKey: false,
    },
  );
  fireEvent.click(
    await screen.findByRole("menuitem", { name: "Edit comment" }),
  );
  const editor = within(mine).getByLabelText("Edit comment");
  fireEvent.change(editor, { target: { value: "Yes, since 2.3." } });
  fireEvent.click(within(mine).getByRole("button", { name: "Save comment" }));
  await waitFor(() => {
    expect(api.update).toHaveBeenCalledWith(2, "Yes, since 2.3.");
  });
});

it("resolves a thread optimistically and collapses it", async () => {
  const api = fakeApi();
  let release: () => void = () => undefined;
  api.resolve.mockImplementation(
    () =>
      new Promise<void>((done) => {
        release = done;
      }),
  );
  mount(api, () => false);
  fireEvent.click(
    await screen.findByRole("button", { name: "Resolve thread" }),
  );
  expect(
    await screen.findByRole("button", { name: /Unresolve thread/ }),
  ).toBeDefined();
  expect(api.resolve).toHaveBeenCalledWith(1, true);
  release();
});

it("posts a comment or a thread, and comments before closing", async () => {
  const api = fakeApi();
  mount(api, () => false);
  const form = screen.getByRole("form", { name: "Add a comment" });
  const box = within(form).getByLabelText("Comment");
  expect(
    within(form).getByRole("button", { name: "Close issue" }),
  ).toBeDefined();
  fireEvent.change(box, { target: { value: "Done." } });
  expect(
    within(form).getByRole("button", { name: "Comment & close issue" }),
  ).toBeDefined();
  fireEvent.click(within(form).getByRole("button", { name: "Comment" }));
  await waitFor(() => {
    expect(api.create).toHaveBeenCalledWith("Done.", false);
  });
  await waitFor(() => {
    expect(box).toHaveProperty("value", "");
  });
});
