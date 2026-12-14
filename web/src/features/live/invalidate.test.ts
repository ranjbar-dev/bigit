import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { QueryClient, QueryObserver, skipToken } from "@tanstack/react-query";
import { Invalidator } from "./invalidate";

let client: QueryClient;
let fetches: Record<string, number>;

function watch(key: unknown[]) {
  const name = JSON.stringify(key);
  fetches[name] = 0;
  const observer = new QueryObserver(client, {
    queryKey: key,
    queryFn: () => {
      fetches[name] += 1;
      return fetches[name];
    },
  });
  return observer.subscribe(() => {});
}

beforeEach(() => {
  vi.useFakeTimers();
  client = new QueryClient({
    defaultOptions: { queries: { gcTime: Infinity } },
  });
  fetches = {};
});
afterEach(() => {
  client.clear();
  vi.useRealTimers();
});

describe("Invalidator", () => {
  it("coalesces a burst per topic and refetches only matching active queries", async () => {
    watch(["tree", 5, "main", "", false]);
    watch(["issues", 5]);
    client.setQueryData(["refs", 5, false], []);
    await vi.runAllTimersAsync();
    const invalidations = vi.spyOn(client, "invalidateQueries");
    const live = new Invalidator(client, { dirty: () => false });
    for (let i = 0; i < 50; i++) live.changed("project:5:repository");
    live.changed("issue:1");
    await vi.advanceTimersByTimeAsync(249);
    expect(invalidations).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(invalidations).toHaveBeenCalledTimes(1);
    await vi.runAllTimersAsync();
    expect(fetches['["tree",5,"main","",false]']).toBe(2);
    expect(fetches['["issues",5]']).toBe(1);
    // The inactive branch list is only marked stale.
    expect(client.getQueryState(["refs", 5, false])?.isInvalidated).toBe(true);
  });

  it("holds changes while the page is dirty and applies them when clean", async () => {
    watch(["tree", 5, "main", "", false]);
    await vi.runAllTimersAsync();
    let dirty = true;
    const held: boolean[] = [];
    const live = new Invalidator(client, {
      dirty: () => dirty,
      onHeld: (value) => held.push(value),
    });
    live.changed("project:5:repository");
    await vi.advanceTimersByTimeAsync(2000);
    expect(held).toEqual([true]);
    expect(fetches['["tree",5,"main","",false]']).toBe(1);
    dirty = false;
    await vi.advanceTimersByTimeAsync(1000);
    expect(held).toEqual([true, false]);
    await vi.runAllTimersAsync();
    expect(fetches['["tree",5,"main","",false]']).toBe(2);
    live.dispose();
  });

  it("waits for writes in flight without a notice", async () => {
    watch(["issues", 5]);
    await vi.runAllTimersAsync();
    let busy = true;
    const held: boolean[] = [];
    const live = new Invalidator(client, {
      dirty: () => false,
      busy: () => busy,
      onHeld: (value) => held.push(value),
    });
    live.changed("project:5:issues");
    await vi.advanceTimersByTimeAsync(1000);
    expect(fetches['["issues",5]']).toBe(1);
    busy = false;
    await vi.advanceTimersByTimeAsync(250);
    await vi.runAllTimersAsync();
    expect(fetches['["issues",5]']).toBe(2);
    expect(held).toEqual([]);
    live.dispose();
  });

  it("refetches through the loader when a reader uses skipToken", async () => {
    watch(["resource", "a/b"]);
    await vi.runAllTimersAsync();
    // A second component reads the same query without loading it.
    const reader = new QueryObserver(client, {
      queryKey: ["resource", "a/b"],
      queryFn: skipToken,
    });
    const off = reader.subscribe(() => {});
    const live = new Invalidator(client, { dirty: () => false });
    live.changed("project:5");
    await vi.advanceTimersByTimeAsync(250);
    await vi.runAllTimersAsync();
    expect(fetches['["resource","a/b"]']).toBe(2);
    expect(client.getQueryState(["resource", "a/b"])?.status).toBe("success");
    off();
    live.dispose();
  });

  it("applies held changes on request", async () => {
    watch(["issues", 5]);
    await vi.runAllTimersAsync();
    const live = new Invalidator(client, { dirty: () => true });
    live.changed("project:5:issues");
    await vi.advanceTimersByTimeAsync(300);
    expect(fetches['["issues",5]']).toBe(1);
    live.release();
    await vi.runAllTimersAsync();
    expect(fetches['["issues",5]']).toBe(2);
    live.dispose();
  });
});
