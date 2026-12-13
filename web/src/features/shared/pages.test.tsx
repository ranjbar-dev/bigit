import { it, expect } from "vitest";
import { renderHook, act, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { usePages } from "./pages";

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
