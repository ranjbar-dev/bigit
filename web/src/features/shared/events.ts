"use client";
import { useEffect, useRef } from "react";

export type LiveUpdate = { topic: string; change: string };

type Listener = {
  topics: string[];
  handle: (update: LiveUpdate) => void;
};

/** The server accepts at most 50 topics per stream. */
const MAX_TOPICS = 50;

/**
 * One EventSource per tab, shared by every `useLiveUpdates` caller. It is
 * reopened (after the current render settles) when the union of topics
 * changes, and closed when the last listener unmounts (page change or sign-out).
 */
const stream = {
  listeners: new Set<Listener>(),
  source: undefined as EventSource | undefined,
  key: "",
  scheduled: false,
};

function deliver(update: LiveUpdate) {
  for (const listener of stream.listeners)
    if (update.topic === "*" || listener.topics.includes(update.topic))
      listener.handle(update);
}

function sync() {
  stream.scheduled = false;
  const topics = [
    ...new Set([...stream.listeners].flatMap((listener) => listener.topics)),
  ]
    .sort()
    .slice(0, MAX_TOPICS);
  const key = topics.join(",");
  if (key === stream.key && (stream.source || !key)) return;
  stream.source?.close();
  stream.source = undefined;
  stream.key = key;
  if (!key || typeof EventSource === "undefined") return;
  const source = new EventSource(
    "/-/events/stream?topics=" + encodeURIComponent(key),
  );
  stream.source = source;
  let ready = false;
  source.addEventListener("ready", () => {
    // There is no replay: after a reconnect, refetch what might have changed.
    if (ready) deliver({ topic: "*", change: "resync" });
    ready = true;
  });
  source.addEventListener("resync", () => {
    deliver({ topic: "*", change: "resync" });
  });
  source.addEventListener("update", (event) => {
    try {
      const data: unknown = JSON.parse(String(event.data));
      if (
        typeof data === "object" &&
        data !== null &&
        "topic" in data &&
        "change" in data &&
        typeof data.topic === "string" &&
        typeof data.change === "string"
      )
        deliver({ topic: data.topic, change: data.change });
    } catch {
      // Ignore malformed events; the next resync refetches everything.
    }
  });
}

function schedule() {
  if (stream.scheduled) return;
  stream.scheduled = true;
  queueMicrotask(sync);
}

/**
 * Subscribes to the server's event stream (`GET /-/events/stream`) for
 * `topics` (`todos`, `issue:<id>`, `mr:<id>`) and calls `onUpdate` for each
 * change. A `resync` and every reconnect report `{topic: "*", change:
 * "resync"}` so the caller refetches what it shows. The browser's EventSource
 * reconnects on its own; there is no polling fallback.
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
    if (!key) return;
    const listener: Listener = {
      topics: key.split(","),
      handle: (update) => {
        handler.current(update);
      },
    };
    stream.listeners.add(listener);
    schedule();
    return () => {
      stream.listeners.delete(listener);
      schedule();
    };
  }, [key]);
}
