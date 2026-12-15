"use client";
import { Loading } from "@/components/ui/spinner";
import { useContext, useState } from "react";
import { KeyRound } from "lucide-react";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import { TimeAgo } from "@/features/issues/components";
import {
  Field,
  Form,
  Panel,
  ReadOnlySession,
  Retry,
} from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { LoadMore, usePages } from "@/features/shared/pages";
import { conflict } from "@/features/namespaces/validation";
import { api, complete, read, type Models } from "@/lib/api/client";
import type { Project } from "./model";

type DeployKey = Models["DeployKey"];

/** A deploy key from the form: an OpenSSH public key, like user SSH keys. */
export const deployKeySchema = z.object({
  title: z
    .string()
    .trim()
    .min(1, "Enter a title.")
    .max(128, "The title can be at most 128 characters."),
  key: z
    .string()
    .trim()
    .max(16384)
    .regex(
      /^(ssh-ed25519|ecdsa-sha2-nistp(256|384|521)|ssh-rsa) [A-Za-z0-9+/]+=*(?: [^\r\n]*)?$/,
      "Paste an OpenSSH public key (Ed25519, ECDSA or RSA).",
    ),
  can_push: z
    .literal("on")
    .optional()
    .transform((value) => value === "on"),
  expires_at: z.union([
    z.literal("").transform(() => null),
    z.iso
      .date()
      .transform((value) => value + "T00:00:00Z")
      .refine(
        (value) => Date.parse(value) > Date.now(),
        "Select a future expiration date.",
      ),
  ]),
});

const taken = conflict(
  "This key can’t be added: it is already registered, as a user’s SSH key or another deploy key, or the project is archived.",
);

function AddKey({
  project,
  done,
}: {
  project: Project;
  done: () => Promise<unknown>;
}) {
  return (
    <Panel>
      <Form
        label="Add new deploy key"
        submit="Add key"
        className="max-w-2xl"
        describe={taken}
        onSave={async (fields) => {
          const body = deployKeySchema.parse(fields);
          await sudo(fields.password);
          await read(
            api.POST("/api/v1/projects/{id}/deploy_keys", {
              params: { path: { id: project.id } },
              body,
            }),
          );
          toast.success("Deploy key added.");
          await done();
        }}
      >
        <h3 className="font-semibold">Add new deploy key</h3>
        <Field label="Title">
          <Input name="title" required maxLength={128} autoComplete="off" />
        </Field>
        <Field
          label="Key"
          hint="Paste a public key that starts with ssh-ed25519, ecdsa-sha2-nistp256/384/521 or ssh-rsa (3072 bits or more). Never paste a private key."
        >
          <textarea
            name="key"
            required
            rows={4}
            maxLength={16384}
            autoComplete="off"
            spellCheck={false}
            className="w-full rounded-lg border border-zinc-300 bg-panel p-3 font-mono text-xs dark:border-zinc-600"
          />
        </Field>
        <label className="flex items-start gap-2">
          <input
            type="checkbox"
            name="can_push"
            className="mt-1 size-4 accent-indigo-600"
          />
          <span className="grid">
            <span className="font-medium">
              Grant write permissions to this key
            </span>
            <span className="text-sm text-muted">
              Allow this key to push to the repository. It can never push to a
              protected branch or tag.
            </span>
          </span>
        </label>
        <Field
          label="Expiration date (optional)"
          hint="The key stops working at midnight UTC on this date."
        >
          <Input type="date" name="expires_at" />
        </Field>
        <CurrentPassword />
      </Form>
    </Panel>
  );
}

function KeyRow({
  item,
  canChange,
  project,
  done,
}: {
  item: DeployKey;
  canChange: boolean;
  project: Project;
  done: () => Promise<unknown>;
}) {
  const format = useFormat();
  const [removing, setRemoving] = useState(false);
  return (
    <li className="grid gap-3 p-4">
      <div className="flex flex-wrap items-start gap-3">
        <KeyRound className="mt-1 shrink-0 text-muted" size={16} aria-hidden />
        <div className="grid min-w-0 flex-1 gap-1">
          <strong className="wrap-anywhere">{item.title}</strong>
          <code className="text-xs wrap-anywhere text-muted">
            {item.key_type} · {item.fingerprint_sha256}
          </code>
          <p className="text-xs text-muted">
            {item.can_push ? "Read-write" : "Read-only"} ·{" "}
            {item.expires_at
              ? "Expires " + format.dateTime(item.expires_at)
              : "Never expires"}{" "}
            · Last used{" "}
            {item.last_used_at ? (
              <TimeAgo value={item.last_used_at} />
            ) : (
              "never"
            )}
          </p>
        </div>
        {canChange && !removing && (
          <Button
            variant="outline"
            onClick={() => {
              setRemoving(true);
            }}
          >
            Remove <span className="sr-only">deploy key {item.title}</span>
          </Button>
        )}
      </div>
      {removing && (
        <Form
          label={"Remove deploy key " + item.title}
          submit="Remove deploy key"
          className="max-w-xl"
          onSave={async (fields) => {
            await sudo(fields.password);
            await complete(
              api.DELETE("/api/v1/projects/{id}/deploy_keys/{key_id}", {
                params: { path: { id: project.id, key_id: item.id } },
              }),
            );
            toast.success("Deploy key removed.");
            await done();
          }}
        >
          <p>
            Remove <strong className="wrap-anywhere">{item.title}</strong>?
            Anything using it loses access to this repository at once.
          </p>
          <CurrentPassword />
          <Button
            type="button"
            variant="ghost"
            onClick={() => {
              setRemoving(false);
            }}
          >
            Cancel
          </Button>
        </Form>
      )}
    </li>
  );
}

/** Settings > Repository > Deploy keys (AUTH-8), for Maintainers. */
export function DeployKeys({ project }: { project: Project }) {
  const readOnly = useContext(ReadOnlySession);
  const [adding, setAdding] = useState(false);
  const keys = usePages<DeployKey>(["deploy-keys", project.id], (query) =>
    api.GET("/api/v1/projects/{id}/deploy_keys", {
      params: { path: { id: project.id }, query },
    }),
  );
  const canChange = !readOnly;
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <p className="max-w-3xl text-sm text-muted">
        Deploy keys give a server or script read-only (or read-write) access to
        this repository over SSH only. Deploy keys can never push to protected
        branches or tags, and never use the API or the web UI.
      </p>
      {canChange && !project.archived && (
        <div>
          <Button
            variant={adding ? "outline" : "default"}
            aria-expanded={adding}
            onClick={() => {
              setAdding(!adding);
            }}
          >
            {adding ? "Cancel" : "Add new key"}
          </Button>
        </div>
      )}
      {adding && !project.archived && (
        <AddKey
          project={project}
          done={async () => {
            setAdding(false);
            await keys.refetch();
          }}
        />
      )}
      {keys.isPending ? (
        <Loading variant="panel" />
      ) : keys.isError ? (
        <Retry error={keys.error} refetch={keys.refetch} />
      ) : keys.items.length ? (
        <Panel className="p-0 sm:p-0">
          <ul aria-label="Deploy keys" className="divide-y divide-line">
            {keys.items.map((item) => (
              <KeyRow
                key={item.id}
                item={item}
                project={project}
                canChange={canChange}
                done={keys.refetch}
              />
            ))}
          </ul>
        </Panel>
      ) : (
        <p className="text-muted">No deploy keys yet.</p>
      )}
      <LoadMore list={keys} />
    </div>
  );
}
