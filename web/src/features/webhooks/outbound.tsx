"use client";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Alert, describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { api, ApiFailure, read } from "@/lib/api/client";

const KEY = ["admin", "outbound_requests"];
export const MAX_ENTRIES = 1000;

/** One entry per line; blank lines and duplicates are dropped. */
export function parseAllowlist(text: string) {
  const entries: string[] = [];
  for (const line of text.split(/[\r\n]+/)) {
    const entry = line.trim();
    if (entry && !entries.includes(entry)) entries.push(entry);
  }
  return entries;
}

/** Checks entry syntax the way docs/API.md describes it; the server decides. */
export function allowlistProblem(entries: string[]) {
  if (entries.length > MAX_ENTRIES) return "Use at most 1000 entries.";
  const bad = entries.find(
    (entry) => /\s|\/\/|[@?#]/.test(entry) || entry.length > 255,
  );
  if (bad)
    return (
      "“" + bad + "” is not a host name, address, CIDR range or host:port."
    );
  return undefined;
}

/** Admin > Settings > Network > Outbound requests (administrators in sudo mode). */
export function OutboundRequests() {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const settings = useQuery({
    queryKey: KEY,
    queryFn: () => read(api.GET("/api/v1/admin/settings/outbound_requests")),
  });
  const [text, setText] = useState<string>();
  const [failure, setFailure] = useState("");
  const save = useMutation({
    mutationFn: (entries: string[]) =>
      read(
        api.PUT("/api/v1/admin/settings/outbound_requests", {
          body: { outbound_local_requests_allowlist: entries },
        }),
      ),
    onSuccess: (saved) => {
      client.setQueryData(KEY, saved);
      setText(undefined);
      toast.success("Outbound requests settings saved.");
    },
    onError: (error) => {
      setFailure(
        error instanceof ApiFailure && error.status === 400
          ? (error.detail ??
              "One of the entries is not valid. Unspecified, multicast and broadcast addresses can’t be allowed.")
          : describeFailure(error),
      );
    },
  });
  if (settings.isPending) return <Loading />;
  if (settings.isError)
    return <Retry error={settings.error} refetch={settings.refetch} />;
  const value =
    text ?? settings.data.outbound_local_requests_allowlist.join("\n");
  const entries = parseAllowlist(value);
  return (
    <Panel className="max-w-3xl">
      <form
        method="post"
        aria-label="Outbound requests"
        className="grid gap-4"
        onSubmit={(event) => {
          event.preventDefault();
          setFailure("");
          const problem = allowlistProblem(entries);
          if (problem) {
            setFailure(problem);
            return;
          }
          save.mutate(entries);
        }}
      >
        <div className="grid gap-1">
          <h2 className="font-semibold">
            Local IP addresses and domain names that hooks can access
          </h2>
          <p className="text-sm text-muted">
            Webhooks may not reach loopback, private, link-local or other local
            destinations, or use plain http, unless the destination is listed
            here. Entries in{" "}
            <code className="font-mono">BIGIT__OUTBOUND_ALLOWLIST</code> on the
            server apply too.
          </p>
        </div>
        <label className="grid gap-1.5">
          <span className="font-medium">Allowlist</span>
          <textarea
            value={value}
            rows={10}
            spellCheck={false}
            autoComplete="off"
            aria-describedby="allowlist-hint"
            className="w-full rounded-lg border border-zinc-300 bg-panel px-3 py-2 font-mono text-xs dark:border-zinc-600"
            onChange={(event) => {
              setText(event.target.value);
            }}
          />
          <span id="allowlist-hint" className="text-xs text-muted">
            One per line: a host (<code>hooks.internal</code>), a wildcard (
            <code>*.corp.example</code>), an address (<code>10.0.0.5</code>), a
            CIDR range (<code>10.1.0.0/16</code>), each optionally with{" "}
            <code>:port</code>. {entries.length} of {MAX_ENTRIES} entries.
          </span>
        </label>
        {failure && <Alert>{failure}</Alert>}
        <div>
          <Button
            type="submit"
            disabled={!hydrated || save.isPending || text === undefined}
          >
            {save.isPending ? "Saving…" : "Save changes"}
          </Button>
        </div>
      </form>
    </Panel>
  );
}
