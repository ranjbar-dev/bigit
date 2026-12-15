import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LiveConnection, type LiveUpdate, type Source } from "./connection";

class FakeSource implements Source {
  readyState = 0;
  closed = false;
  private listeners = new Map<string, ((event: MessageEvent) => void)[]>();
  constructor(readonly url: string) {}
  get topics() {
    return decodeURIComponent(this.url.split("topics=")[1] ?? "").split(",");
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }
  close() {
    this.closed = true;
    this.readyState = 2;
  }
  emit(type: string, data: unknown = {}) {
    if (type === "ready") this.readyState = 1;
    for (const listener of this.listeners.get(type) ?? [])
      listener(new MessageEvent(type, { data: JSON.stringify(data) }));
  }
  fail(state: number) {
    this.readyState = state;
    this.emit("error");
  }
}

let sources: FakeSource[];
let ready: string[][];
function connection() {
  return new LiveConnection({
    open: (url) => {
      const source = new FakeSource(url);
      sources.push(source);
      return source;
    },
    random: () => 1,
    onReady: (topics) => ready.push(topics),
  });
}
const open = () => sources.filter((s) => !s.closed);

beforeEach(() => {
  vi.useFakeTimers();
  sources = [];
  ready = [];
});
afterEach(() => {
  vi.useRealTimers();
});

describe("LiveConnection", () => {
  it("shares one stream, counts references and batches topic changes", () => {
    const live = connection();
    const a: LiveUpdate[] = [];
    const b: LiveUpdate[] = [];
    const offA = live.subscribe(["project:1", "user:2"], (u) => a.push(u));
    const offB = live.subscribe(["project:1", "issue:3"], (u) => b.push(u));
    expect(sources).toHaveLength(0);
    vi.advanceTimersByTime(100);
    expect(sources).toHaveLength(1);
    expect(sources[0].topics).toEqual(["project:1", "user:2", "issue:3"]);
    sources[0].emit("ready");
    sources[0].emit("update", { topic: "project:1", change: "updated" });
    sources[0].emit("update", { topic: "issue:3", change: "notes" });
    expect(a).toEqual([{ topic: "project:1", change: "updated" }]);
    expect(b).toHaveLength(2);
    // One topic is still referenced by the other subscriber.
    offB();
    vi.advanceTimersByTime(100);
    expect(sources).toHaveLength(2);
    expect(sources[1].topics).toEqual(["project:1", "user:2"]);
    // Make before break: the old stream delivers until the new one is ready.
    expect(sources[0].closed).toBe(false);
    sources[1].emit("ready");
    expect(sources[0].closed).toBe(true);
    // Unchanged topic sets do not reopen; the last unsubscribe closes.
    const offC = live.subscribe(["user:2"], () => {});
    vi.advanceTimersByTime(100);
    expect(sources).toHaveLength(2);
    offC();
    offA();
    vi.advanceTimersByTime(100);
    expect(open()).toHaveLength(0);
    expect(ready.at(-1)).toEqual([]);
  });

  it("does not resync on navigation but does after every gap", () => {
    const live = connection();
    const seen: LiveUpdate[] = [];
    live.subscribe(["project:1"], (u) => seen.push(u));
    vi.advanceTimersByTime(100);
    sources[0].emit("ready");
    expect(seen).toEqual([]);
    // The browser reconnects by itself after the stream ended.
    sources[0].fail(0);
    sources[0].emit("ready");
    expect(seen).toEqual([{ topic: "project:1", change: "resync" }]);
    // The server says events were dropped.
    sources[0].emit("resync");
    expect(seen).toHaveLength(2);
  });

  it("backs off with jitter after a refused stream and resyncs when back", () => {
    const live = connection();
    const seen: LiveUpdate[] = [];
    live.subscribe(["project:1"], (u) => seen.push(u));
    vi.advanceTimersByTime(100);
    sources[0].emit("ready");
    sources[0].fail(2);
    expect(sources[0].closed).toBe(true);
    vi.advanceTimersByTime(999);
    expect(sources).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(sources).toHaveLength(2);
    sources[1].fail(2);
    vi.advanceTimersByTime(1999);
    expect(sources).toHaveLength(2);
    vi.advanceTimersByTime(1);
    expect(sources).toHaveLength(3);
    sources[2].emit("ready");
    expect(seen).toEqual([{ topic: "project:1", change: "resync" }]);
    // The delay is capped.
    for (let i = 0; i < 20; i++) {
      sources.at(-1)?.fail(2);
      vi.advanceTimersByTime(60_000);
    }
    expect(sources.length).toBeGreaterThan(20);
  });

  it("breaks before making when a replacement stream is refused", () => {
    const live = connection();
    const seen: LiveUpdate[] = [];
    const off = live.subscribe(["project:1"], (u) => seen.push(u));
    vi.advanceTimersByTime(100);
    sources[0].emit("ready");
    live.subscribe(["project:2"], (u) => seen.push(u));
    off();
    vi.advanceTimersByTime(100);
    // The tab's second stream is refused (stream caps): close the old one
    // and open the new topics at once, without waiting for a backoff.
    sources[1].fail(2);
    expect(sources[0].closed).toBe(true);
    expect(sources).toHaveLength(3);
    expect(sources[2].topics).toEqual(["project:2"]);
    sources[2].emit("ready");
    expect(seen).toEqual([{ topic: "project:2", change: "resync" }]);
    // Refused again: the usual backoff, not a loop.
    sources[2].fail(2);
    expect(sources).toHaveLength(3);
    vi.advanceTimersByTime(1000);
    expect(sources).toHaveLength(4);
  });

  it("goes online immediately instead of waiting for the backoff", () => {
    const live = connection();
    live.subscribe(["project:1"], () => {});
    vi.advanceTimersByTime(100);
    sources[0].fail(2);
    live.online();
    expect(sources).toHaveLength(2);
  });

  it("pauses while the tab is hidden for long and resyncs on return", () => {
    const live = connection();
    const seen: LiveUpdate[] = [];
    live.subscribe(["group:4"], (u) => seen.push(u));
    vi.advanceTimersByTime(100);
    sources[0].emit("ready");
    // A short absence keeps the stream.
    live.hidden(true);
    vi.advanceTimersByTime(60_000);
    live.hidden(false);
    expect(open()).toHaveLength(1);
    live.hidden(true);
    vi.advanceTimersByTime(5 * 60_000);
    expect(open()).toHaveLength(0);
    // Topic changes while paused do not reconnect.
    live.subscribe(["user:1"], () => {});
    vi.advanceTimersByTime(100);
    expect(open()).toHaveLength(0);
    live.hidden(false);
    expect(open()).toHaveLength(1);
    expect(open()[0].topics).toEqual(["group:4", "user:1"]);
    open()[0].emit("ready");
    expect(seen).toEqual([{ topic: "group:4", change: "resync" }]);
  });

  it("caps topics, keeping the most important first", () => {
    const live = new LiveConnection({
      open: (url) => {
        const source = new FakeSource(url);
        sources.push(source);
        return source;
      },
      maxTopics: 3,
    });
    live.subscribe(["issue:1", "issue:2", "issue:3"], () => {});
    live.subscribe(["user:9"], () => {}, 0);
    vi.advanceTimersByTime(100);
    expect(sources[0].topics).toEqual(["user:9", "issue:1", "issue:2"]);
  });

  it("ignores events of replaced streams and malformed data", () => {
    const live = connection();
    const seen: LiveUpdate[] = [];
    const off = live.subscribe(["project:1"], (u) => seen.push(u));
    vi.advanceTimersByTime(100);
    sources[0].emit("ready");
    off();
    live.subscribe(["project:2"], (u) => seen.push(u));
    vi.advanceTimersByTime(100);
    sources[1].emit("ready");
    sources[0].emit("update", { topic: "project:1", change: "updated" });
    sources[1].emit("update", "not json");
    sources[1].emit("update", { topic: 1 });
    expect(seen).toEqual([]);
  });
  it("catches up a subscription once its topics are carried", () => {
    const live = connection();
    const area: LiveUpdate[] = [];
    live.subscribe(["project:1"], (u) => area.push(u));
    vi.advanceTimersByTime(100);
    sources[0].emit("ready");
    // A task's job topic, learned from loaded data: one resync once carried.
    const job: LiveUpdate[] = [];
    live.subscribe(["job:7"], (u) => job.push(u), { catchUp: true });
    vi.advanceTimersByTime(100);
    expect(live.carries(["job:7"])).toBe(false);
    sources[1].emit("ready");
    expect(live.carries(["job:7", "project:1"])).toBe(true);
    expect(job).toEqual([{ topic: "job:7", change: "resync" }]);
    // Plain subscriptions are not refetched by a topic change.
    expect(area).toEqual([]);
    sources[1].emit("update", { topic: "job:7", change: "updated" });
    expect(job).toHaveLength(2);
    // Already carried: the catch-up comes on the next tick.
    const again: LiveUpdate[] = [];
    live.subscribe(["job:7"], (u) => again.push(u), { catchUp: true });
    vi.advanceTimersByTime(0);
    expect(again).toEqual([{ topic: "job:7", change: "resync" }]);
  });

  it("reports a refused stream as down until one delivers", () => {
    const live = connection();
    let changes = 0;
    live.watch(() => {
      changes += 1;
    });
    live.subscribe(["project:1"], () => {});
    vi.advanceTimersByTime(100);
    expect(live.down()).toBe(false);
    // Refused (per-user cap): closed before it was ready.
    sources[0].fail(2);
    expect(live.down()).toBe(true);
    expect(live.down(5000)).toBe(false);
    vi.advanceTimersByTime(5000);
    expect(live.down(5000)).toBe(true);
    expect(live.carries(["project:1"])).toBe(false);
    expect(changes).toBeGreaterThan(0);
    const last = sources.at(-1);
    last?.emit("ready");
    expect(live.down()).toBe(false);
    expect(live.carries(["project:1"])).toBe(true);
  });
});
