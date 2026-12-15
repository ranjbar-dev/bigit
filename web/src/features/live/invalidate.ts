/**
 * Turns area events into TanStack Query invalidations: one per topic at most
 * every `delayMs` (a burst of events is one refetch), only active queries
 * refetch (inactive ones are just marked stale), and nothing is refetched
 * under a user who is editing: the topics are held, a notice offers a reload,
 * and they are applied as soon as the page has no unsaved input any more.
 */
import {
  skipToken,
  type Query,
  type QueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import { staleQueries } from "./topics";

export type InvalidatorOptions = {
  delayMs?: number;
  /** Re-check held topics this often (ms). */
  recheckMs?: number;
  /** Whether the page has unsaved input that a refetch could disturb. */
  dirty: () => boolean;
  /** Whether a write is in flight: refetches wait for it, without a notice. */
  busy?: () => boolean;
  /** Held topics exist (`true`) or were all applied (`false`). */
  onHeld?: (held: boolean) => void;
};

export class Invalidator {
  private readonly timers = new Map<string, ReturnType<typeof setTimeout>>();
  private readonly held = new Set<string>();
  private recheck?: ReturnType<typeof setInterval>;
  private readonly delayMs: number;
  private readonly recheckMs: number;

  constructor(
    private readonly client: QueryClient,
    private readonly options: InvalidatorOptions,
  ) {
    this.delayMs = options.delayMs ?? 250;
    this.recheckMs = options.recheckMs ?? 1000;
  }

  /** Something on `topic` changed (or must be refetched after a gap). */
  changed(topic: string) {
    if (!staleQueries(topic) || this.timers.has(topic)) return;
    this.timers.set(
      topic,
      setTimeout(() => {
        this.timers.delete(topic);
        if (this.options.dirty()) this.hold(topic);
        else if (this.options.busy?.()) this.changed(topic);
        else this.apply([topic]);
      }, this.delayMs),
    );
  }

  /** Apply every held topic now (the user chose to see the changes). */
  release() {
    const topics = [...this.held];
    this.held.clear();
    this.stopRecheck();
    this.options.onHeld?.(false);
    this.apply(topics);
  }

  dispose() {
    for (const timer of this.timers.values()) clearTimeout(timer);
    this.timers.clear();
    this.held.clear();
    this.stopRecheck();
  }

  private hold(topic: string) {
    const first = this.held.size === 0;
    this.held.add(topic);
    if (!first) return;
    this.options.onHeld?.(true);
    this.recheck = setInterval(() => {
      if (!this.options.dirty() && !this.options.busy?.()) this.release();
    }, this.recheckMs);
  }

  private stopRecheck() {
    clearInterval(this.recheck);
    this.recheck = undefined;
  }

  private apply(topics: string[]) {
    const predicates = topics
      .map((topic) => staleQueries(topic))
      .filter((p): p is (key: QueryKey) => boolean => p !== undefined);
    if (!predicates.length) return;
    const predicate = (query: Query) =>
      predicates.some((p) => p(query.queryKey));
    // Mark every match stale; inactive ones refetch when next shown.
    const active = this.client
      .getQueryCache()
      .findAll({ predicate, type: "active" });
    void this.client.invalidateQueries({ predicate, refetchType: "none" });
    for (const query of active) {
      // Refetch through an observer that can fetch: some components only
      // read a query another one loads (`queryFn: skipToken`), and the
      // query's own options may be theirs. A fetch already running is kept,
      // but it may have started before this change: fetch once more after it.
      const loader = query.observers.find(
        (observer) =>
          observer.options.queryFn !== undefined &&
          observer.options.queryFn !== skipToken,
      );
      if (!loader) continue;
      const running = query.state.fetchStatus === "fetching";
      void loader.refetch({ cancelRefetch: false }).then(() => {
        if (running) void loader.refetch({ cancelRefetch: false });
      });
    }
  }
}
