import { afterEach, describe, expect, it, vi } from "vitest";
import { act, render } from "@testing-library/react";
import {
  QueryClient,
  QueryClientProvider,
  QueryObserver,
} from "@tanstack/react-query";
import { useElevated } from "@/features/auth/sudo";
import { Invalidator } from "./invalidate";

function Probe({ seen }: { seen: boolean[] }) {
  seen.push(useElevated());
  return null;
}

afterEach(() => {
  vi.useRealTimers();
});

describe("live account refetches and sudo mode", () => {
  it("keep the session elevated while the server says so", async () => {
    vi.useFakeTimers();
    const client = new QueryClient({
      defaultOptions: { queries: { gcTime: Infinity, staleTime: 30000 } },
    });
    const until = new Date(Date.now() + 10 * 60_000).toISOString();
    let name = "Ada";
    let fetches = 0;
    // The shell's account query (the server keeps returning the same window).
    const loader = new QueryObserver(client, {
      queryKey: ["user"],
      queryFn: () => {
        fetches += 1;
        return { id: 7, name, sudo_expires_at: until };
      },
    });
    const stop = loader.subscribe(() => {});
    await vi.advanceTimersByTimeAsync(100);
    const seen: boolean[] = [];
    render(
      <QueryClientProvider client={client}>
        <Probe seen={seen} />
      </QueryClientProvider>,
    );
    // Bounded steps: running every timer would jump past the sudo window.
    await act(async () => {
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(seen.at(-1)).toBe(true);
    const live = new Invalidator(client, { dirty: () => false });
    // An unrelated account change (and one with no visible change) refetches.
    name = "Ada L.";
    live.changed("user:7");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    live.changed("user:7");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(fetches).toBe(3);
    const first = seen.indexOf(true);
    expect(seen.slice(first).every(Boolean)).toBe(true);
    live.dispose();
    stop();
    client.clear();
  });
});
