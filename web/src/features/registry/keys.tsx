"use client";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { KeyRound, Recycle, Trash2 } from "lucide-react";
import { toast } from "sonner";
import type { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Alert, describeFailure, Panel, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { TimeAgo } from "@/features/issues/components";
import { readAll } from "@/features/issues/model";
import { api, ApiFailure, complete, read, type Models } from "@/lib/api/client";
import { signingKeySchema, type SigningKey } from "./model";
import { ConfirmDialog, toastFailure } from "./ui";

export type KeyScope =
  | { kind: "project"; id: number }
  | { kind: "group"; id: number }
  | { kind: "instance" };

function keyQuery(scope: KeyScope) {
  return [
    "signing_keys",
    scope.kind,
    scope.kind === "instance" ? 0 : scope.id,
  ] as const;
}

function listKeys(scope: KeyScope) {
  return readAll<SigningKey>((cursor) => {
    const query = { cursor, per_page: 100 };
    if (scope.kind === "project")
      return api.GET("/api/v1/projects/{id}/signing_keys", {
        params: { path: { id: String(scope.id) }, query },
      });
    if (scope.kind === "group")
      return api.GET("/api/v1/groups/{id}/signing_keys", {
        params: { path: { id: scope.id }, query },
      });
    return api.GET("/api/v1/admin/signing_keys", { params: { query } });
  });
}

function createKey(scope: KeyScope, body: Models["CreateSigningKey"]) {
  if (scope.kind === "project")
    return read(
      api.POST("/api/v1/projects/{id}/signing_keys", {
        params: { path: { id: String(scope.id) } },
        body,
      }),
    );
  if (scope.kind === "group")
    return read(
      api.POST("/api/v1/groups/{id}/signing_keys", {
        params: { path: { id: scope.id } },
        body,
      }),
    );
  return read(api.POST("/api/v1/admin/signing_keys", { body }));
}

function deleteKey(scope: KeyScope, key: number) {
  if (scope.kind === "project")
    return complete(
      api.DELETE("/api/v1/projects/{id}/signing_keys/{key_id}", {
        params: { path: { id: String(scope.id), key_id: key } },
      }),
    );
  if (scope.kind === "group")
    return complete(
      api.DELETE("/api/v1/groups/{id}/signing_keys/{key_id}", {
        params: { path: { id: scope.id, key_id: key } },
      }),
    );
  return complete(
    api.DELETE("/api/v1/admin/signing_keys/{key_id}", {
      params: { path: { key_id: key } },
    }),
  );
}

/** Trusted cosign public keys of a project, a group or the instance. */
export function SigningKeys({ scope }: { scope: KeyScope }) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const keys = useQuery({
    queryKey: keyQuery(scope),
    queryFn: () => listKeys(scope),
  });
  const [draft, setDraft] = useState({ name: "", public_key: "" });
  const [errors, setErrors] = useState<{ name?: string; public_key?: string }>(
    {},
  );
  const [failure, setFailure] = useState("");
  const [removing, setRemoving] = useState<SigningKey>();
  const add = useMutation({
    mutationFn: (body: z.infer<typeof signingKeySchema>) =>
      createKey(scope, body),
    onSuccess: (key) => {
      toast.success("Signing key “" + key.name + "” added.");
      setDraft({ name: "", public_key: "" });
      void client.invalidateQueries({ queryKey: keyQuery(scope) });
    },
    onError: (error) => {
      setFailure(
        error instanceof ApiFailure && error.status === 409
          ? "This key is already trusted here."
          : error instanceof ApiFailure && error.status === 400
            ? (error.detail ??
              "Paste an ECDSA P-256 or Ed25519 public key in PEM format.")
            : describeFailure(error),
      );
    },
  });
  const who =
    scope.kind === "project"
      ? "this project"
      : scope.kind === "group"
        ? "every project in this group and its subgroups"
        : "every project on this instance";
  return (
    <div className="grid max-w-3xl grid-cols-[minmax(0,1fr)] gap-4">
      <p className="text-sm text-muted">
        Signatures made with these cosign keys (ECDSA P-256 or Ed25519) count as
        verified for {who}.
      </p>
      {keys.isPending ? (
        <Loading />
      ) : keys.isError ? (
        <Retry error={keys.error} refetch={keys.refetch} />
      ) : keys.data.length ? (
        <ul
          className="divide-y divide-line rounded-lg border border-line"
          aria-label="Signing keys"
        >
          {keys.data.map((key) => (
            <li key={key.id} className="flex flex-wrap items-center gap-3 p-3">
              <KeyRound aria-hidden size={18} className="shrink-0 text-muted" />
              <div className="grid min-w-0 flex-1 gap-0.5">
                <strong className="wrap-anywhere">{key.name}</strong>
                <span className="text-xs text-muted">
                  Key ID {key.id} · {key.algorithm} · added{" "}
                  <TimeAgo value={key.created_at} />
                </span>
                <code
                  className="font-mono text-xs break-all text-muted"
                  title="SHA-256 fingerprint"
                >
                  SHA256:{key.fingerprint}
                </code>
              </div>
              <Button
                variant="outline"
                size="icon"
                className="size-8"
                aria-label={"Delete signing key " + key.name}
                title="Delete signing key"
                onClick={() => {
                  setRemoving(key);
                }}
              >
                <Trash2 />
              </Button>
            </li>
          ))}
        </ul>
      ) : (
        <p className="rounded-lg border border-line p-4 text-muted">
          No signing keys yet.
        </p>
      )}
      <form
        method="post"
        noValidate
        aria-label="Add signing key"
        className="grid gap-3 rounded-lg border border-line p-4"
        onSubmit={(event) => {
          event.preventDefault();
          setFailure("");
          const parsed = signingKeySchema.safeParse(draft);
          if (!parsed.success) {
            const next: { name?: string; public_key?: string } = {};
            for (const issue of parsed.error.issues) {
              const field = issue.path[0] as "name" | "public_key";
              next[field] ??= issue.message;
            }
            setErrors(next);
            return;
          }
          setErrors({});
          add.mutate(parsed.data);
        }}
      >
        <h3 className="font-semibold">Add a signing key</h3>
        <label className="grid gap-1.5">
          <span className="font-medium">Name</span>
          <Input
            value={draft.name}
            maxLength={100}
            aria-invalid={!!errors.name}
            aria-describedby="key-name-hint"
            onChange={(event) => {
              setDraft({ ...draft, name: event.target.value });
            }}
          />
          {errors.name && (
            <span
              id="key-name-hint"
              className="text-xs text-red-700 dark:text-red-400"
            >
              {errors.name}
            </span>
          )}
        </label>
        <label className="grid gap-1.5">
          <span className="font-medium">Public key (PEM)</span>
          <textarea
            value={draft.public_key}
            rows={5}
            spellCheck={false}
            autoComplete="off"
            placeholder={
              "-----BEGIN PUBLIC KEY-----\n…\n-----END PUBLIC KEY-----"
            }
            aria-invalid={!!errors.public_key}
            aria-describedby="key-pem-hint"
            className="w-full rounded-lg border border-zinc-300 bg-panel px-3 py-2 font-mono text-xs aria-invalid:border-red-500 dark:border-zinc-600"
            onChange={(event) => {
              setDraft({ ...draft, public_key: event.target.value });
            }}
          />
          <span
            id="key-pem-hint"
            className={
              errors.public_key
                ? "text-xs text-red-700 dark:text-red-400"
                : "text-xs text-muted"
            }
          >
            {errors.public_key ??
              "The contents of cosign.pub. Private keys are never needed."}
          </span>
        </label>
        {failure && <Alert>{failure}</Alert>}
        <div>
          <Button type="submit" disabled={!hydrated || add.isPending}>
            {add.isPending ? "Adding…" : "Add key"}
          </Button>
        </div>
      </form>
      {removing && (
        <ConfirmDialog
          open
          onOpenChange={(open) => {
            if (!open) setRemoving(undefined);
          }}
          title="Delete signing key?"
          action="Delete key"
          onConfirm={async () => {
            await deleteKey(scope, removing.id);
            toast.success("Signing key “" + removing.name + "” deleted.");
            await client.invalidateQueries({ queryKey: keyQuery(scope) });
          }}
        >
          <p>
            Signatures made with <strong>{removing.name}</strong> stop counting
            as verified at once. Projects that require signed images will deny
            pulls of images signed only with it.
          </p>
        </ConfirmDialog>
      )}
    </div>
  );
}

/** Admin > Container registry: instance signing keys and garbage collection. */
export function AdminRegistry() {
  const hydrated = useHydrated();
  const gc = useMutation({
    mutationFn: () => complete(api.POST("/api/v1/admin/registry/gc")),
    onSuccess: () => {
      toast.success(
        "Garbage collection started. Unreferenced blobs older than 24 hours are removed.",
      );
    },
    onError: (error) => {
      toastFailure(error, "Garbage collection is already running.");
    },
  });
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-6">
      <Panel className="grid max-w-3xl gap-3">
        <h2 className="flex items-center gap-2 font-semibold">
          <Recycle aria-hidden size={18} />
          Garbage collection
        </h2>
        <p className="text-sm text-muted">
          Removes manifests no tag reaches, and blobs and upload sessions
          nothing references, after a 24-hour grace period. It also runs every
          day. The registry stays online while it runs.
        </p>
        <div>
          <Button
            disabled={!hydrated || gc.isPending}
            onClick={() => {
              gc.mutate();
            }}
          >
            {gc.isPending ? "Starting…" : "Run garbage collection"}
          </Button>
        </div>
      </Panel>
      <section className="grid gap-3" aria-labelledby="instance-keys">
        <h2 id="instance-keys" className="text-lg font-semibold">
          Instance signing keys
        </h2>
        <SigningKeys scope={{ kind: "instance" }} />
      </section>
    </div>
  );
}
