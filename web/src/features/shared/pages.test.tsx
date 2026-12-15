import { it, expect } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { keepWithin, usePages } from "./pages";

it("requests the next keyset page only on demand", async () => {
  const client = new QueryClient();
  const cursors: Array<number | undefined> = [];
  const { result } = renderHook(
    () =>
      usePages(["pages"], ({ cursor }) => {
        cursors.push(cursor);
        const response = new Response(null, {
          headers: cursor ? {} : { "X-Next-Cursor": "41" },
        });
        return Promise.resolve({ response, data: cursor ? [44] : [32, 41] });
      }),
    {
      wrapper: ({ children }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    },
  );
  await waitFor(() => {
    expect(result.current.items).toEqual([32, 41]);
  });
  expect(cursors).toEqual([undefined]);
  await act(async () => {
    await result.current.fetchNextPage();
  });
  await waitFor(() => {
    expect(result.current.items).toEqual([32, 41, 44]);
  });
  expect(cursors).toEqual([undefined, 41]);
  expect(result.current.hasNextPage).toBe(false);
});

it("keeps previous results only while the resource part of the key matches", () => {
  const keep = keepWithin(["group", 7, "projects", "b"], 2);
  const previous = { items: [1] };
  expect(keep(previous, { queryKey: ["group", 7, "projects", "a"] })).toBe(
    previous,
  );
  expect(
    keep(previous, { queryKey: ["group", 8, "projects", "b"] }),
  ).toBeUndefined();
  expect(keep(previous, undefined)).toBeUndefined();
});

it("shows the previous page while a filter change loads", async () => {
  const client = new QueryClient();
  let release: () => void = () => undefined;
  const { result, rerender } = renderHook(
    ({ search }: { search: string }) =>
      usePages(
        ["group", 7, search],
        () =>
          new Promise<{ response: Response; data: string[] }>((resolve) => {
            const done = () => {
              resolve({ response: new Response(null), data: [search] });
            };
            if (search === "a") done();
            else release = done;
          }),
        { scope: 2 },
      ),
    {
      initialProps: { search: "a" },
      wrapper: ({ children }) => (
        <QueryClientProvider client={client}>{children}</QueryClientProvider>
      ),
    },
  );
  await waitFor(() => {
    expect(result.current.items).toEqual(["a"]);
  });
  rerender({ search: "b" });
  expect(result.current.isPending).toBe(false);
  expect(result.current.isPlaceholderData).toBe(true);
  expect(result.current.items).toEqual(["a"]);
  act(() => {
    release();
  });
  await waitFor(() => {
    expect(result.current.items).toEqual(["b"]);
  });
  expect(result.current.isPlaceholderData).toBe(false);
});
