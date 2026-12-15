"use client";
import { useEffect, useRef, useSyncExternalStore } from "react";
import { liveConnection, type LiveUpdate } from "@/features/live/connection";

export type { LiveUpdate };

/**
 * Subscribes to the server's event stream (`GET /-/events/stream`) for
 * `topics` (`todos`, `issue:<id>`, `mr:<id>`, `pipeline:<id>`, `job:<id>`,
 * `board:<id>`) and calls `onUpdate` for each change. A `resync` and every
 * reconnect after a gap report `{topic: "*", change: "resync"}` once so the
 * caller refetches what it shows. All callers share the tab's one stream
 * (`features/live/connection.ts`), which also carries the page areas.
 *
 * `catchUp`: the caller learned its topics from data it already loaded (a
 * task's job, a merge request's id), so it is reported one `resync` as soon
 * as the stream carries them; nothing that changed in between is lost.
 */
export function useLiveUpdates(
  topics: string[],
  onUpdate: (update: LiveUpdate) => void,
  { catchUp = false }: { catchUp?: boolean } = {},
) {
  const handler = useRef(onUpdate);
  useEffect(() => {
    handler.current = onUpdate;
  });
  const key = topics.join(",");
  useEffect(() => {
    const connection = liveConnection();
    if (!key || !connection) return;
    let resync = false;
    return connection.subscribe(
      key.split(","),
      (update) => {
        if (update.change !== "resync") {
          handler.current(update);
          return;
        }
        // One resync per gap, however many topics this caller follows.
        if (resync) return;
        resync = true;
        queueMicrotask(() => {
          resync = false;
          handler.current({ topic: "*", change: "resync" });
        });
      },
      { catchUp },
    );
  }, [key, catchUp]);
}

/** How often a view polls while its live topics are not delivered (ms). */
export const FALLBACK_POLL_MS = 5000;

/**
 * Whether the tab's stream delivers every one of `topics` now (false on the
 * server, without topics, and while the stream is refused or reconnecting).
 */
export function useLiveCarried(topics: string[]): boolean {
  const key = topics.join(",");
  return useSyncExternalStore(
    (listener) => liveConnection()?.watch(listener) ?? (() => undefined),
    () => !!key && (liveConnection()?.carries(key.split(",")) ?? false),
    () => false,
  );
}

/**
 * A `refetchInterval` for a view that waits for something to finish (a
 * running task, a pending delivery): nothing while the stream delivers its
 * `topics` (their events refetch it), a slow poll while it does not, so a
 * refused or dropped stream never leaves the view stuck.
 */
export function useLiveFallback(
  topics: string[],
  active: boolean,
  ms = FALLBACK_POLL_MS,
): number | false {
  const carried = useLiveCarried(topics);
  return active && !carried ? ms : false;
}
