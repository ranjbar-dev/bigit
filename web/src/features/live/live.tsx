"use client";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { usePathname } from "next/navigation";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { RefreshCw, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { hasUnsavedChanges } from "@/features/markdown/unsaved";
import { writing } from "@/lib/api/client";
import { liveConnection } from "./connection";
import { pageDirty } from "./dirty";
import { Invalidator } from "./invalidate";
import { routeTopics } from "./topics";

/** Whether area changes are waiting for the user to finish editing. */
const held = {
  value: false,
  listeners: new Set<() => void>(),
  set(value: boolean) {
    if (held.value === value) return;
    held.value = value;
    for (const listener of held.listeners) listener();
  },
  subscribe(listener: () => void) {
    held.listeners.add(listener);
    return () => {
      held.listeners.delete(listener);
    };
  },
};

const invalidators = new WeakMap<QueryClient, Invalidator>();

function invalidator(client: QueryClient) {
  let existing = invalidators.get(client);
  if (!existing) {
    existing = new Invalidator(client, {
      dirty: () => pageDirty(document.getElementById("main")),
      busy: () => writing(),
      onHeld: (value) => {
        held.set(value);
      },
    });
    invalidators.set(client, existing);
  }
  return existing;
}

/**
 * Keeps the queries of `topics` (area topics, see `topics.ts`) fresh: their
 * events, and every gap in the stream, invalidate the matching queries. Pages
 * get their topics from the route automatically (`LiveUpdates`); a feature
 * calls this only for areas its route does not imply.
 */
export function useLive(topics: string[], priority = 1) {
  const client = useQueryClient();
  const key = topics.join(",");
  useEffect(() => {
    const connection = liveConnection();
    if (!connection || !key) return;
    const target = invalidator(client);
    return connection.subscribe(
      key.split(","),
      ({ topic }) => {
        target.changed(topic);
      },
      priority,
    );
  }, [client, key, priority]);
}

type Account = { id: number; is_admin?: boolean };
type Resource = { kind: "project" | "group"; id: number } | undefined;

/**
 * Mounted once in the shell: follows the areas of the current route (the
 * signed-in user's lists, the project or group and the lists its page shows,
 * instance lists on administration and explore pages) and shows a notice
 * instead of refetching while the user has unsaved input.
 */
export function LiveUpdates({
  user,
  resource,
}: {
  user: Account | undefined;
  resource: Resource;
}) {
  const pathname = usePathname();
  useLive(routeTopics(pathname, user, resource), 0);
  const client = useQueryClient();
  const waiting = useSyncExternalStore(
    (listener) => held.subscribe(listener),
    () => held.value,
    () => false,
  );
  const [dismissed, setDismissed] = useState(false);
  const last = useRef(waiting);
  useEffect(() => {
    if (waiting && !last.current) setDismissed(false);
    last.current = waiting;
  }, [waiting]);
  if (!waiting || dismissed) return null;
  const drafts = hasUnsavedChanges();
  return (
    <div
      role="status"
      data-live-notice=""
      className="fixed inset-x-4 bottom-4 z-50 mx-auto flex max-w-xl flex-wrap items-center gap-3 rounded-lg border border-line bg-panel p-3 shadow-lg"
    >
      <RefreshCw aria-hidden size={16} className="text-accent" />
      <p className="mr-auto text-sm">
        This page changed on the server.
        {drafts
          ? " Reload to see the changes; your unsaved changes would be lost."
          : " Your edits are kept until you save or cancel them."}
      </p>
      {drafts ? (
        <Button
          variant="outline"
          onClick={() => {
            location.reload();
          }}
        >
          Reload
        </Button>
      ) : (
        <Button
          variant="outline"
          onClick={() => {
            invalidator(client).release();
          }}
        >
          Show changes
        </Button>
      )}
      <Button
        variant="ghost"
        onClick={() => {
          setDismissed(true);
        }}
      >
        <X aria-hidden />
        <span className="sr-only">Dismiss</span>
      </Button>
    </div>
  );
}
