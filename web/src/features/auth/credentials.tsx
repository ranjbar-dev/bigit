"use client";
import { useFormat } from "@/features/shared/format";
import { useState } from "react";
import Link from "next/link";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Field, Form, Panel, Retry, Section } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { usePages, LoadMore } from "@/features/shared/pages";
import { api, read, complete, type Models } from "@/lib/api/client";
import { CurrentPassword, sudo } from "./sudo";

const projectScopes = [
  "read_repository",
  "write_repository",
  "read_registry",
  "write_registry",
  "read_package",
  "write_package",
] as const;
const scopes = ["read_api", "api", ...projectScopes] as const;
const name = z.string().trim().min(1).max(128);
const expiry = z.iso
  .date()
  .transform((value) => value + "T00:00:00Z")
  .refine(
    (value) => Date.parse(value) > Date.now(),
    "Select a future expiration date.",
  );
const tokenSchema = z.object({
  name,
  expires_at: expiry.refine(
    (value) => Date.parse(value) <= Date.now() + 365 * 86400000,
    "Select a date within the next 365 days.",
  ),
  scopes: z.array(z.enum(scopes)).min(1, "Choose at least one scope."),
});
const scopedTokenSchema = tokenSchema.extend({
  name: name
    .max(100)
    .regex(/^[^\p{Cc}]+$/u, "Use a name without control characters."),
  scopes: z.array(z.enum(projectScopes)).min(1, "Choose at least one scope."),
});
const sshSchema = z.object({
  title: name,
  public_key: z
    .string()
    .trim()
    .max(16384)
    .regex(
      /^(ssh-ed25519|ecdsa-sha2-nistp(256|384|521)|ssh-rsa) [A-Za-z0-9+/]+=*(?: [^\r\n]*)?$/,
      "Paste your OpenSSH public key.",
    ),
  expires_at: z.union([z.literal("").transform(() => null), expiry]),
});
const gpgSchema = z.object({
  public_key: z
    .string()
    .trim()
    .max(65536)
    .regex(
      /^-----BEGIN PGP PUBLIC KEY BLOCK-----[\s\S]+-----END PGP PUBLIC KEY BLOCK-----$/,
      "Paste an ASCII-armored public key.",
    ),
});
const options = {
  tokens: {
    title: "Personal access tokens",
    label: "token",
    list: "/api/v1/user/tokens",
    remove: "/api/v1/user/tokens/{id}",
    description: "Limit each token to the scopes and lifetime it needs.",
  },
  ssh: {
    title: "SSH keys",
    label: "SSH key",
    list: "/api/v1/user/ssh_keys",
    remove: "/api/v1/user/ssh_keys/{id}",
    description: "Use an Ed25519, ECDSA or RSA (3072 bits or more) public key.",
  },
  gpg: {
    title: "GPG keys",
    label: "GPG key",
    list: "/api/v1/user/gpg_keys",
    remove: "/api/v1/user/gpg_keys/{id}",
    description: "Add your public key for commit signature verification.",
  },
} as const;
type Kind = keyof typeof options;
type Credential = Models["TokenInfo"] | Models["SshKey"] | Models["GpgKey"];

export function AddCredential({
  kind,
  refresh,
  close,
  createScopedToken,
}: {
  kind: Kind;
  refresh: () => Promise<unknown>;
  close: () => void;
  createScopedToken?: (
    body: Models["CreateToken"],
  ) => Promise<Models["IssuedToken"]>;
}) {
  const allowedScopes = createScopedToken ? projectScopes : scopes;
  const [issued, setIssued] = useState<string>();
  if (issued)
    return (
      <Panel className="grid gap-4">
        <h2 className="font-semibold">Save your token now</h2>
        <p>
          You won’t be able to view it again. Store it in a password manager.
        </p>
        <code
          aria-label="New token"
          className="select-all rounded-lg border border-line p-3 wrap-anywhere"
        >
          {issued}
        </code>
        <Button onClick={close}>Done</Button>
      </Panel>
    );
  const token = kind === "tokens";
  return (
    <Panel>
      <Form
        submit={token ? "Create token" : "Add " + options[kind].label}
        onSave={async (fields) => {
          if (token) {
            const body = (
              createScopedToken ? scopedTokenSchema : tokenSchema
            ).parse({
              ...fields,
              scopes: allowedScopes.filter((scope) => fields[scope] === "on"),
            });
            if (!createScopedToken) await sudo(fields.password);
            const result = createScopedToken
              ? await createScopedToken(body)
              : await read(api.POST("/api/v1/user/tokens", { body }));
            setIssued(result.token);
          } else if (kind === "ssh") {
            const body = sshSchema.parse(fields);
            await sudo(fields.password);
            await read(api.POST("/api/v1/user/ssh_keys", { body }));
          } else {
            const body = gpgSchema.parse(fields);
            await sudo(fields.password);
            await read(api.POST("/api/v1/user/gpg_keys", { body }));
          }
          if (!token) close();
          await refresh();
        }}
      >
        {kind !== "gpg" && (
          <Field label={token ? "Token name" : "Title"}>
            <Input
              name={token ? "name" : "title"}
              maxLength={createScopedToken ? 100 : 128}
              required
            />
          </Field>
        )}
        {token ? (
          <fieldset className="grid gap-3 sm:grid-cols-2">
            <legend className="mb-2 font-medium">Scopes</legend>
            {allowedScopes.map((scope) => (
              <label
                key={scope}
                className="flex items-center gap-2 font-mono text-xs"
              >
                <input
                  type="checkbox"
                  name={scope}
                  className="size-4 accent-indigo-600"
                />
                {scope}
              </label>
            ))}
          </fieldset>
        ) : (
          <Field label="Public key" hint="Never paste a private key.">
            <textarea
              name="public_key"
              required
              autoComplete="off"
              spellCheck={false}
              rows={5}
              maxLength={kind === "ssh" ? 16384 : 65536}
              className="w-full rounded-lg border border-line p-3 font-mono text-xs"
            />
          </Field>
        )}
        {kind !== "gpg" && (
          <Field
            label="Expiration date"
            hint={
              token
                ? "Expires at midnight UTC, within 365 days."
                : "Optional. Expiration is at midnight UTC."
            }
          >
            <Input type="date" name="expires_at" required={token} />
          </Field>
        )}
        {!createScopedToken && <CurrentPassword />}
      </Form>
    </Panel>
  );
}

export function CredentialRow({
  item,
  kind,
  refresh,
  revokeScopedToken,
}: {
  item: Credential;
  kind: Kind;
  refresh: () => Promise<unknown>;
  revokeScopedToken?: (tokenId: number) => Promise<void>;
}) {
  const format = useFormat();
  const [confirm, setConfirm] = useState(false);
  const primary =
    "name" in item ? item.name : "title" in item ? item.title : item.key_id;
  const secondary =
    "scopes" in item
      ? item.token_prefix + "… · " + item.scopes.join(", ")
      : "fingerprint" in item
        ? item.fingerprint
        : item.fingerprint_sha256;
  return (
    <li className="grid gap-3 p-4">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div className="grid min-w-0 flex-1 gap-2 wrap-anywhere">
          <strong className="font-medium">{primary}</strong>
          <span className="font-mono text-xs text-muted">{secondary}</span>
          {"scopes" in item && (
            <span className="text-xs text-muted">
              {item.last_used_at
                ? "Last used " + format.dateTime(item.last_used_at)
                : "Never used"}
            </span>
          )}
          {"expires_at" in item && item.expires_at && (
            <span className="text-xs text-muted">
              Expires {format.dateTime(item.expires_at)}
            </span>
          )}
        </div>
        <Button
          variant="outline"
          onClick={() => {
            setConfirm(!confirm);
          }}
        >
          {confirm ? "Cancel" : "Revoke"}
        </Button>
      </div>
      {confirm && (
        <Form
          submit={"Revoke " + options[kind].label}
          onSave={async (fields) => {
            if (revokeScopedToken) await revokeScopedToken(item.id);
            else {
              await sudo(fields.password);
              await complete(
                api.DELETE(options[kind].remove, {
                  params: { path: { id: item.id } },
                }),
              );
            }
            setConfirm(false);
            await refresh();
          }}
        >
          {revokeScopedToken ? (
            <p className="wrap-anywhere">
              Revoke {primary}? Any integration using this token will lose
              access immediately.
            </p>
          ) : (
            <CurrentPassword />
          )}
        </Form>
      )}
    </li>
  );
}

export function Credentials({ kind }: { kind: Kind }) {
  const [adding, setAdding] = useState(false);
  const { title, description, label, list } = options[kind];
  const entries = usePages<Credential>([kind], (query) =>
    api.GET(list, { params: { query } }),
  );
  return (
    <Section
      title={title}
      description={description}
      actions={
        <Button
          variant={adding ? "outline" : "default"}
          onClick={() => {
            setAdding(!adding);
          }}
        >
          {adding ? "Close" : "Add new " + label}
        </Button>
      }
    >
      {kind === "ssh" && (
        <Link className="w-fit text-accent hover:underline" href="/-/ssh-help">
          Verify SSH host key
        </Link>
      )}
      {adding && (
        <AddCredential
          kind={kind}
          refresh={entries.refetch}
          close={() => {
            setAdding(false);
          }}
        />
      )}
      {entries.isPending ? (
        <Loading />
      ) : entries.isError ? (
        <Retry error={entries.error} refetch={entries.refetch} />
      ) : entries.items.length ? (
        <Panel className="p-0 sm:p-0">
          <ul aria-label={title} className="divide-y divide-line">
            {entries.items.map((item) => (
              <CredentialRow
                key={item.id}
                item={item}
                kind={kind}
                refresh={entries.refetch}
              />
            ))}
          </ul>
          <LoadMore list={entries} />
        </Panel>
      ) : (
        <Panel>
          <p className="text-muted">
            No {title.toLowerCase()} yet. Add a {label} to get started.
          </p>
        </Panel>
      )}
    </Section>
  );
}
