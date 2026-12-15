/**
 * The tab's single connection to `GET /-/events/stream` (server-sent events).
 *
 * Components subscribe to topics with reference counting; the stream carries
 * the union of all subscribed topics in its query string. When that set
 * changes (a page mounts or unmounts), the changes are batched for a moment
 * and a new stream is opened; the old one is closed only once the new one is
 * ready, so no event is lost on navigation. Events are not replayed by the
 * server: after any gap (a dropped or refused stream, a stream that ended, a
 * tab that was hidden long enough to be paused, the browser going offline)
 * every subscribed topic is reported as `resync` so its data is refetched.
 */

export type LiveUpdate = { topic: string; change: string };
export type Handler = (update: LiveUpdate) => void;

/** The part of `EventSource` the connection uses (tests pass a fake). */
export type Source = {
  readonly readyState: number;
  addEventListener(type: string, listener: (event: MessageEvent) => void): void;
  close(): void;
};

export type Options = {
  /** Opens a stream; `EventSource` in browsers. */
  open: (url: string) => Source;
  /** Batch topic changes for this long before reopening (ms). */
  batchMs?: number;
  /** Close the stream after the tab was hidden this long (ms). */
  hiddenMs?: number;
  /** The server accepts at most this many topics per stream. */
  maxTopics?: number;
  /** First and largest reconnect delay (ms) for refused or failed streams. */
  retryMs?: number;
  maxRetryMs?: number;
  random?: () => number;
  /** Called with the topics of the stream that is ready (or `[]` when closed). */
  onReady?: (topics: string[]) => void;
};

const CLOSED = 2;
const CONNECTING = 0;
const OPEN = 1;

type Subscription = {
  topics: string[];
  handle: Handler;
  /** Lower numbers keep their topics when there are more than the server cap. */
  priority: number;
  order: number;
  /** Report one `resync` once a ready stream carries all its topics. */
  catchUp: boolean;
  /** A ready stream has carried all its topics since it subscribed. */
  live: boolean;
};

export type SubscribeOptions = {
  priority?: number;
  /**
   * The caller loaded its data before subscribing (it learned the topic from
   * that data), so changes between the load and the moment the stream carries
   * the topic would be lost: report one `resync` as soon as it is carried.
   */
  catchUp?: boolean;
};

type Stream = {
  source: Source;
  key: string;
  topics: string[];
  /** The first `ready` was seen (later ones follow automatic reconnects). */
  ready: boolean;
  /** Report a resync for every topic when this stream becomes ready. */
  resync: boolean;
  /** Opened while another stream still delivered (make before break). */
  replacing: boolean;
};

export class LiveConnection {
  private readonly options: Required<Omit<Options, "onReady">> &
    Pick<Options, "onReady">;
  private readonly subscriptions = new Set<Subscription>();
  private order = 0;
  /** The stream that delivers events now, and one being opened to replace it. */
  private current?: Stream;
  private next?: Stream;
  private batch?: ReturnType<typeof setTimeout>;
  private retry?: ReturnType<typeof setTimeout>;
  private attempt = 0;
  private hiddenTimer?: ReturnType<typeof setTimeout>;
  /** Closed while the tab is hidden for long, or offline. */
  private paused = false;
  private gap = false;
  /** Listeners of `carries` and `down` (see `watch`). */
  private readonly watchers = new Set<() => void>();
  /** Since when no stream delivers although topics are followed (ms epoch). */
  private downSince?: number;

  constructor(options: Options) {
    this.options = {
      batchMs: 100,
      hiddenMs: 5 * 60_000,
      maxTopics: 50,
      retryMs: 1000,
      maxRetryMs: 60_000,
      random: Math.random,
      ...options,
    };
  }

  /** Follow `topics`; returns the unsubscribe function. */
  subscribe(
    topics: string[],
    handle: Handler,
    options: SubscribeOptions | number = {},
  ): () => void {
    const { priority = 1, catchUp = false } =
      typeof options === "number" ? { priority: options } : options;
    const subscription: Subscription = {
      topics: [...new Set(topics)],
      handle,
      priority,
      order: this.order++,
      catchUp,
      live: false,
    };
    this.subscriptions.add(subscription);
    this.schedule();
    // Already carried by the ready stream: catch up right away.
    if (catchUp && this.carries(subscription.topics))
      setTimeout(() => {
        if (this.subscriptions.has(subscription)) this.catchUp();
      }, 0);
    return () => {
      if (this.subscriptions.delete(subscription)) this.schedule();
    };
  }

  /** Whether a ready stream delivers every one of `topics` now. */
  carries(topics: string[]): boolean {
    const stream = this.current;
    if (!stream?.ready || stream.source.readyState !== OPEN) return false;
    return topics.every((topic) => stream.topics.includes(topic));
  }

  /**
   * Whether the tab follows topics but no stream has delivered them for
   * `ms` (refused, failed or reconnecting); a hidden, paused tab is not down.
   */
  down(ms = 0, now = Date.now()): boolean {
    return this.downSince !== undefined && now - this.downSince >= ms;
  }

  /** Called whenever `carries` or `down` may have changed; returns unwatch. */
  watch(listener: () => void): () => void {
    this.watchers.add(listener);
    return () => {
      this.watchers.delete(listener);
    };
  }

  /** The topics the stream should carry: most important first, capped. */
  topics(): string[] {
    const ranked = [...this.subscriptions].sort(
      (a, b) => a.priority - b.priority || a.order - b.order,
    );
    const seen = new Set<string>();
    for (const subscription of ranked)
      for (const topic of subscription.topics) seen.add(topic);
    return [...seen].slice(0, this.options.maxTopics);
  }

  /** The tab became hidden (`true`) or visible again (`false`). */
  hidden(hidden: boolean) {
    clearTimeout(this.hiddenTimer);
    this.hiddenTimer = undefined;
    if (hidden) {
      this.hiddenTimer = setTimeout(() => {
        this.paused = true;
        this.closeAll();
      }, this.options.hiddenMs);
      return;
    }
    this.resume();
  }

  /** The browser is back online: reconnect now instead of waiting. */
  online() {
    this.resume();
    if (
      this.retry !== undefined ||
      this.current?.source.readyState === CLOSED
    ) {
      clearTimeout(this.retry);
      this.retry = undefined;
      this.attempt = 0;
      this.gap = true;
      this.reopen();
    }
  }

  /** Close everything (sign-out, tests). */
  dispose() {
    clearTimeout(this.batch);
    clearTimeout(this.retry);
    clearTimeout(this.hiddenTimer);
    this.batch = this.retry = this.hiddenTimer = undefined;
    this.subscriptions.clear();
    this.closeAll();
  }

  private resume() {
    if (!this.paused) return;
    this.paused = false;
    this.gap = true;
    this.sync();
  }

  private schedule() {
    if (this.batch !== undefined) return;
    this.batch = setTimeout(() => {
      this.batch = undefined;
      this.sync();
    }, this.options.batchMs);
  }

  private sync() {
    if (this.paused) return;
    const topics = this.topics();
    const key = topics.join(",");
    if (!key) {
      clearTimeout(this.retry);
      this.retry = undefined;
      this.closeAll();
      return;
    }
    const target = this.next ?? this.current;
    if (target?.key === key && this.retry === undefined) return;
    if (this.retry !== undefined) return;
    this.open(topics);
  }

  private reopen() {
    const topics = this.topics();
    if (!topics.length || this.paused) return;
    this.open(topics);
  }

  private open(topics: string[]) {
    const key = topics.join(",");
    this.next?.source.close();
    const stream: Stream = {
      source: this.options.open(
        "/-/events/stream?topics=" + encodeURIComponent(key),
      ),
      key,
      topics,
      ready: false,
      resync: this.gap,
      replacing: this.current !== undefined,
    };
    this.gap = false;
    this.next = stream;
    const { source } = stream;
    source.addEventListener("ready", () => {
      const gap = stream.ready || stream.resync;
      stream.ready = true;
      stream.resync = false;
      if (this.next === stream) {
        // Make before break: the old stream delivered until now.
        this.current?.source.close();
        this.current = stream;
        this.next = undefined;
      }
      if (this.current !== stream) return;
      this.attempt = 0;
      this.announce(stream.topics);
      // No replay: whatever happened while disconnected must be refetched.
      if (gap) this.resyncAll();
      else this.catchUp();
    });
    source.addEventListener("resync", () => {
      if (this.current === stream) this.resyncAll();
    });
    source.addEventListener("update", (event) => {
      if (this.current !== stream) return;
      const update = parse(event.data);
      if (update) this.deliver(update);
    });
    source.addEventListener("error", () => {
      if (source.readyState === CONNECTING) {
        // The browser reconnects by itself; the next `ready` resyncs.
        if (stream.ready) this.announce([], true);
        return;
      }
      if (source.readyState !== CLOSED) return;
      // Refused (401, 429, 503…) or failed for good: back off and retry.
      source.close();
      // A gap this stream was to resync is still open.
      if (stream.resync) this.gap = true;
      if (this.next === stream) this.next = undefined;
      if (this.current === stream) {
        this.current = undefined;
        this.gap = true;
        this.announce([], true);
      } else if (!this.current && this.downSince === undefined) {
        // Refused before it ever delivered: nothing follows the topics.
        this.downSince = Date.now();
        this.notify();
      }
      if (this.next) return;
      if (stream.replacing && this.current && !stream.ready) {
        // The server may refuse a second stream for this tab (stream caps):
        // break before make instead, once, then back off as usual.
        this.closeAll();
        this.reopen();
        return;
      }
      this.backoff();
    });
  }

  private backoff() {
    clearTimeout(this.retry);
    const base = Math.min(
      this.options.maxRetryMs,
      this.options.retryMs * 2 ** Math.min(this.attempt, 16),
    );
    this.attempt += 1;
    // Full jitter in the upper half keeps many tabs from reconnecting at once.
    const delay = base / 2 + (this.options.random() * base) / 2;
    this.retry = setTimeout(() => {
      this.retry = undefined;
      this.reopen();
    }, delay);
  }

  private closeAll() {
    const was = this.current;
    this.current?.source.close();
    this.next?.source.close();
    this.current = this.next = undefined;
    if (was) {
      // Whatever changes while closed is unknown when the stream reopens.
      this.gap = true;
      this.announce([], !this.paused && this.subscriptions.size > 0);
    }
  }

  private deliver(update: LiveUpdate) {
    for (const subscription of [...this.subscriptions])
      if (subscription.topics.includes(update.topic))
        subscription.handle(update);
  }

  private resyncAll() {
    for (const subscription of [...this.subscriptions]) {
      if (this.carries(subscription.topics)) subscription.live = true;
      for (const topic of subscription.topics)
        subscription.handle({ topic, change: "resync" });
    }
  }

  /** One `resync` for each catch-up subscription the stream now carries. */
  private catchUp() {
    for (const subscription of [...this.subscriptions]) {
      if (!subscription.catchUp || subscription.live) continue;
      if (!this.carries(subscription.topics)) continue;
      subscription.live = true;
      for (const topic of subscription.topics)
        subscription.handle({ topic, change: "resync" });
    }
  }

  /** Report the delivering stream's topics (`[]` and `down` when none). */
  private announce(topics: string[], down = false) {
    if (down) this.downSince ??= Date.now();
    else this.downSince = undefined;
    this.options.onReady?.(topics);
    this.notify();
  }

  private notify() {
    for (const listener of [...this.watchers]) listener();
  }
}

function parse(data: unknown): LiveUpdate | undefined {
  try {
    const value: unknown = JSON.parse(String(data));
    if (
      typeof value === "object" &&
      value !== null &&
      "topic" in value &&
      "change" in value &&
      typeof value.topic === "string" &&
      typeof value.change === "string"
    )
      return { topic: value.topic, change: value.change };
  } catch {
    // Ignore malformed events; the next resync refetches everything.
  }
  return undefined;
}

let shared: LiveConnection | undefined;

/** The tab's connection (browser only). */
export function liveConnection(): LiveConnection | undefined {
  if (typeof window === "undefined" || typeof EventSource === "undefined")
    return undefined;
  if (!shared) {
    const connection = new LiveConnection({
      open: (url) => new EventSource(url),
      onReady: (topics) => {
        // For tests and diagnostics: which topics are live (ids only).
        document.documentElement.dataset.live = topics.join(" ");
      },
    });
    document.addEventListener("visibilitychange", () => {
      connection.hidden(document.visibilityState === "hidden");
    });
    window.addEventListener("online", () => {
      connection.online();
    });
    shared = connection;
  }
  return shared;
}
