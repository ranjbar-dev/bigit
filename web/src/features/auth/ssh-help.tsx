"use client";
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Fingerprint } from "lucide-react";
import { z } from "zod";
import { api, read } from "@/lib/api/client";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { Field, Panel } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";

const sha256 = z.string().regex(/^SHA256:[A-Za-z0-9+/]{43}$/);

function CompareFingerprint({ value }: { value: string }) {
  const [candidate, setCandidate] = useState("");
  const match = candidate.trim() === value;
  return (
    <>
      <div className="grid min-w-0 gap-2">
        <strong className="wrap-anywhere">
          {window.location.hostname} · Ed25519
        </strong>
        <code
          aria-label="Ed25519 fingerprint"
          className="select-all rounded-lg border border-line bg-zinc-500/5 p-4 text-sm wrap-anywhere"
        >
          {value}
        </code>
      </div>
      <Field
        label="Fingerprint from SSH"
        hint="Paste only the SHA256 fingerprint. The comparison runs in this browser."
      >
        <Input
          autoComplete="off"
          spellCheck={false}
          autoCapitalize="none"
          className="font-mono"
          value={candidate}
          onChange={(event) => {
            setCandidate(event.target.value);
          }}
        />
      </Field>
      <p
        role="status"
        className={
          match
            ? "font-medium text-emerald-700 dark:text-emerald-300"
            : "font-medium text-red-700 dark:text-red-300"
        }
      >
        {candidate.trim() &&
          (match
            ? "The fingerprints match."
            : "The fingerprints differ. Stop the connection.")}
      </p>
    </>
  );
}

export function SshHelp() {
  const result = useQuery({
    queryKey: ["ssh-host-key"],
    staleTime: 0,
    gcTime: 0,
    queryFn: async () => {
      const data = await read(api.GET("/api/v1/ssh_host_key"));
      return sha256.parse(data.fingerprint);
    },
  });
  return (
    <section
      className="grid w-full min-w-0 max-w-xl gap-5"
      aria-labelledby="ssh-title"
    >
      <Panel className="grid gap-5">
        <div className="flex items-center gap-3">
          <Fingerprint className="shrink-0 text-accent" size={28} />
          <h1 id="ssh-title" className="text-2xl font-semibold tracking-tight">
            SSH host key
          </h1>
        </div>
        <p className="leading-relaxed">
          Before your first SSH connection, check the hostname and confirm that
          SSH shows an Ed25519 key. Compare its full SHA256 fingerprint with
          this server’s fingerprint.
        </p>
        {result.isFetching ? (
          <Loading />
        ) : result.error || !result.data ? (
          <div className="grid gap-3">
            <p role="alert">
              The host fingerprint is unavailable. Do not accept the SSH key.
            </p>
            <Button
              variant="outline"
              onClick={() => {
                void result.refetch();
              }}
            >
              Try again
            </Button>
          </div>
        ) : (
          <CompareFingerprint value={result.data} />
        )}
        <p className="rounded-lg border border-amber-500/40 bg-amber-500/10 p-4 leading-relaxed">
          If SSH reports a changed host key or the fingerprint differs, cancel
          the connection. Verify the key with your administrator through a
          trusted channel before updating any saved host keys.
        </p>
      </Panel>
    </section>
  );
}
