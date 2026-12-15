import { useState, type ReactNode } from "react";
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
import { api } from "@/lib/api/client";
import { makeUser } from "@/features/profile/testing";
import { UserPicker, type PickerUser, type UserSource } from "./user-picker";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const person = (id: number, username: string, access_level?: number) => ({
  id,
  username,
  name: username.charAt(0).toUpperCase() + username.slice(1) + " Example",
  avatar_path: null,
  access_level,
});
const ada = person(4, "ada", 50);
const bob = person(5, "bob", 10);
const cleo = person(6, "cleo", 30);

function ok<T>(data: T, headers: Record<string, string> = {}) {
  return { response: new Response(null, { status: 200, headers }), data };
}

type Get = (
  path: string,
  init: { params: { query: Record<string, unknown> } },
) => unknown;

function mockGet(handler: Get) {
  return vi.spyOn(api, "GET").mockImplementation(handler);
}

function Harness({
  source = { kind: "project", id: 7 },
  initial = [],
  onChange,
  ...props
}: {
  source?: UserSource;
  initial?: PickerUser[];
  onChange?: (users: PickerUser[]) => void;
} & Partial<Parameters<typeof UserPicker>[0]>) {
  const [value, setValue] = useState<PickerUser[]>(initial);
  return (
    <UserPicker
      label="Assignee"
      source={source}
      value={value}
      onChange={(next) => {
        setValue(next);
        onChange?.(next);
      }}
      {...props}
    />
  );
}

function mount(node: ReactNode) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  client.setQueryData(["user"], makeUser({ id: 4 }));
  render(<QueryClientProvider client={client}>{node}</QueryClientProvider>);
  return client;
}

const field = () => screen.getByRole("combobox", { name: /assignee/i });
const options = () =>
  within(screen.getByRole("listbox")).getAllByRole("option");

it("lists candidates as soon as it opens and narrows them by search", async () => {
  const get = mockGet((_path, { params }) =>
    Promise.resolve(
      ok(params.query.search === "cl" ? [cleo] : [ada, bob, cleo]),
    ),
  );
  mount(<Harness pinMe />);
  expect(field().getAttribute("aria-expanded")).toBe("false");
  fireEvent.focus(field());
  await waitFor(() => {
    expect(options()).toHaveLength(3);
  });
  expect(get).toHaveBeenCalledWith("/api/v1/projects/{id}/users", {
    params: {
      path: { id: "7" },
      query: { search: undefined, cursor: undefined, per_page: 20 },
    },
  });
  expect(field().getAttribute("aria-expanded")).toBe("true");
  // The signed-in user comes first and is marked; roles are shown.
  expect(options()[0].textContent).toContain("You");
  expect(options()[0].textContent).toContain("Owner");
  expect(options()[1].textContent).toContain("@bob");
  expect(options()[1].textContent).toContain("Guest");

  fireEvent.change(field(), { target: { value: "@cl" } });
  await waitFor(() => {
    expect(options()).toHaveLength(1);
  });
  expect(options()[0].textContent).toContain("@cleo");
  expect(get).toHaveBeenLastCalledWith("/api/v1/projects/{id}/users", {
    params: {
      path: { id: "7" },
      query: { search: "cl", cursor: undefined, per_page: 20 },
    },
  });
});

it("chooses with the keyboard, closes, and clears", async () => {
  mockGet(() => Promise.resolve(ok([ada, bob])));
  const change = vi.fn();
  mount(<Harness onChange={change} />);
  fireEvent.focus(field());
  await waitFor(() => {
    expect(options()).toHaveLength(2);
  });
  expect(field().getAttribute("aria-activedescendant")).toBe(options()[0].id);
  fireEvent.keyDown(field(), { key: "ArrowDown" });
  expect(field().getAttribute("aria-activedescendant")).toBe(options()[1].id);
  fireEvent.keyDown(field(), { key: "Enter" });
  expect(change).toHaveBeenLastCalledWith([bob]);
  expect(field().getAttribute("aria-expanded")).toBe("false");
  const chosen = screen.getByRole("list", { name: "Selected: Assignee" });
  expect(chosen.textContent).toContain("@bob");

  // Escape closes an open list and keeps focus in the field.
  fireEvent.keyDown(field(), { key: "ArrowDown" });
  await waitFor(() => {
    expect(field().getAttribute("aria-expanded")).toBe("true");
  });
  fireEvent.keyDown(field(), { key: "Escape" });
  expect(field().getAttribute("aria-expanded")).toBe("false");

  fireEvent.click(screen.getByRole("button", { name: "Remove @bob" }));
  expect(change).toHaveBeenLastCalledWith([]);
  expect(screen.queryByRole("list", { name: "Selected: Assignee" })).toBeNull();
});

it("keeps the list open in multiple mode and checks selected rows", async () => {
  mockGet(() => Promise.resolve(ok([ada, bob, cleo])));
  const change = vi.fn();
  mount(<Harness multiple inline initial={[cleo]} onChange={change} />);
  await waitFor(() => {
    expect(options()).toHaveLength(3);
  });
  // The current selection comes first.
  expect(options()[0].textContent).toContain("@cleo");
  expect(options()[0].getAttribute("aria-selected")).toBe("true");
  expect(screen.getByRole("listbox").getAttribute("aria-multiselectable")).toBe(
    "true",
  );
  fireEvent.click(options()[1]);
  expect(change).toHaveBeenLastCalledWith([cleo, ada]);
  fireEvent.click(options()[2]);
  expect(change).toHaveBeenLastCalledWith([cleo, ada, bob]);
  expect(screen.getByRole("listbox")).toBeDefined();
  fireEvent.click(options()[0]);
  expect(change).toHaveBeenLastCalledWith([ada, bob]);
});

it("shows rows that cannot be chosen as disabled with the reason", async () => {
  mockGet(() => Promise.resolve(ok([ada, bob])));
  const change = vi.fn();
  mount(
    <Harness
      multiple
      inline
      onChange={change}
      disabledReason={(user) =>
        (user.access_level ?? 0) < 20 ? "Guests cannot review" : undefined
      }
    />,
  );
  await waitFor(() => {
    expect(options()).toHaveLength(2);
  });
  const guest = options()[1];
  expect(guest.getAttribute("aria-disabled")).toBe("true");
  expect(guest.textContent).toContain("Guests cannot review");
  fireEvent.click(guest);
  expect(change).not.toHaveBeenCalled();
});

it("loads the next page on request", async () => {
  const get = mockGet((_path, { params }) =>
    Promise.resolve(
      params.query.cursor === "bob"
        ? ok([cleo])
        : ok([ada, bob], { "X-Next-Cursor": "bob" }),
    ),
  );
  mount(<Harness source={{ kind: "instance", excludeProject: 7 }} inline />);
  await waitFor(() => {
    expect(options()).toHaveLength(2);
  });
  expect(get).toHaveBeenCalledWith("/api/v1/users", {
    params: {
      query: {
        search: undefined,
        cursor: undefined,
        per_page: 20,
        exclude_project_id: 7,
        exclude_group_id: undefined,
      },
    },
  });
  fireEvent.click(screen.getByRole("button", { name: "Load more users" }));
  await waitFor(() => {
    expect(options()).toHaveLength(3);
  });
  expect(screen.queryByRole("button", { name: "Load more users" })).toBeNull();
});

it("reports a failure with a retry, and an empty result", async () => {
  let calls = 0;
  mockGet(() => {
    calls += 1;
    return Promise.resolve(
      calls === 1
        ? { response: new Response(null, { status: 500 }), error: {} }
        : ok([]),
    );
  });
  mount(<Harness inline />);
  expect(await screen.findByText(/Could not load users/)).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Retry" }));
  expect(await screen.findByText("No users to choose from")).toBeDefined();
  expect(screen.queryByRole("listbox")).toBeNull();
});

it("offers special choices first and a hidden form value", async () => {
  mockGet(() => Promise.resolve(ok([ada])));
  const change = vi.fn();
  const { container } = render(
    <QueryClientProvider client={new QueryClient()}>
      <Harness
        name="user_id"
        initial={[bob]}
        specials={[
          { id: -2, username: "None", name: "No assignee", special: true },
        ]}
        onChange={change}
      />
    </QueryClientProvider>,
  );
  expect(
    container.querySelector<HTMLInputElement>('input[name="user_id"]')?.value,
  ).toBe("5");
  fireEvent.click(field());
  await waitFor(() => {
    expect(options().length).toBeGreaterThan(1);
  });
  expect(options()[0].textContent).toBe("No assignee");
  fireEvent.click(options()[0]);
  expect(change).toHaveBeenLastCalledWith([
    { id: -2, username: "None", name: "No assignee", special: true },
  ]);
});
