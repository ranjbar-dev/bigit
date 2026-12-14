"use client";
import { useEffect, useRef } from "react";
import { liveConnection, type LiveUpdate } from "@/features/live/connection";

export type { LiveUpdate };

/**
 * Subscribes to the server's event stream (`GET /-/events/stream`) for
 * `topics` (`todos`, `issue:<id>`, `mr:<id>`, `pipeline:<id>`, `job:<id>`,
 * `board:<id>`) and calls `onUpdate` for each change. A `resync` and every
 * reconnect after a gap report `{topic: "*", change: "resync"}` once so the
 * caller refetches what it shows. All callers share the tab's one stream
 * (`features/live/connection.ts`), which also carries the page areas.
 */
export function useLiveUpdates(
  topics: string[],
  onUpdate: (update: LiveUpdate) => void,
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
    return connection.subscribe(key.split(","), (update) => {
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
    });
  }, [key]);
}
