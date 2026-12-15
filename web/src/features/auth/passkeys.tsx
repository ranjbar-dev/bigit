"use client";
import { useFormat } from "@/features/shared/format";
import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { z } from "zod";
import { api, complete, read, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Alert,
  describeFailure,
  Field,
  Form,
  Panel,
  Retry,
} from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import { CurrentPassword, sudo } from "./sudo";

function supported() {
  return (
    typeof PublicKeyCredential !== "undefined" &&
    typeof PublicKeyCredential.parseCreationOptionsFromJSON === "function" &&
    typeof PublicKeyCredential.parseRequestOptionsFromJSON === "function" &&
    typeof PublicKeyCredential.prototype.toJSON === "function"
  );
}
function serialize(value: Credential | null): unknown {
  if (!(value instanceof PublicKeyCredential))
    throw new DOMException("Cancelled", "NotAllowedError");
  return value.toJSON();
}
export function PasskeyLogin({
  label,
  finish,
}: {
  label: string;
  finish: (state: Models["AuthState"]) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  async function signIn() {
    if (!supported()) {
      setError(
        "Use a browser that supports passkeys over a secure connection.",
      );
      return;
    }
    setBusy(true);
    setError("");
    try {
      const start = await read(api.POST("/api/v1/auth/webauthn/login/start"));
      const publicKey = PublicKeyCredential.parseRequestOptionsFromJSON(
        start.public_key as PublicKeyCredentialRequestOptionsJSON,
      );
      const credential = serialize(
        await navigator.credentials.get({ publicKey }),
      );
      finish(
        await read(
          api.POST("/api/v1/auth/webauthn/login/finish", {
            body: { credential },
          }),
        ),
      );
    } catch (e) {
      setError(describeFailure(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className="grid gap-3">
      <Button
        variant="outline"
        type="button"
        disabled={busy}
        onClick={() => {
          void signIn();
        }}
      >
        {label}
      </Button>
      {error && <Alert>{error}</Alert>}
    </div>
  );
}
export function Passkeys() {
  const format = useFormat();
  const client = useQueryClient();
  const keys = usePages<Models["Passkey"]>(["passkeys"], (query) =>
    api.GET("/api/v1/user/webauthn", { params: { query } }),
  );
  const [editing, setEditing] = useState<number | "new">();
  async function refresh() {
    setEditing(undefined);
    await Promise.all(
      ["user", "sessions", "passkeys"].map((key) =>
        client.invalidateQueries({ queryKey: [key] }),
      ),
    );
  }
  return (
    <Panel className="grid max-w-xl gap-4">
      <h2 className="text-lg font-semibold">Passkeys</h2>
      <p className="text-muted">
        Use a device lock or security key for sign-in. Adding a passkey signs
        out other sessions.
      </p>
      {keys.error ? (
        <Retry error={keys.error} refetch={keys.refetch} />
      ) : keys.isPending ? (
        <Loading />
      ) : keys.items.length === 0 ? (
        <p>No passkeys registered.</p>
      ) : (
        <ul className="divide-y divide-line">
          {keys.items.map((key) => (
            <li className="grid gap-3 py-3" key={key.id}>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="min-w-0 wrap-anywhere">
                  <strong>{key.name}</strong>
                  <p className="text-sm text-muted">
                    {key.last_used_at
                      ? "Last used " + format.dateTime(key.last_used_at)
                      : "Never used"}
                  </p>
                </div>
                <Button
                  variant="outline"
                  onClick={() => {
                    setEditing(key.id);
                  }}
                >
                  Remove
                </Button>
              </div>
              {editing === key.id && (
                <Form
                  submit="Confirm removal"
                  onSave={async (fields) => {
                    await sudo(fields.password);
                    await complete(
                      api.DELETE("/api/v1/user/webauthn/{id}", {
                        params: { path: { id: key.id } },
                      }),
                    );
                    await refresh();
                  }}
                >
                  <CurrentPassword />
                </Form>
              )}
            </li>
          ))}
        </ul>
      )}
      <LoadMore list={keys} />
      {editing === "new" ? (
        <Form
          submit="Add passkey"
          onSave={async (fields) => {
            const name = z.string().trim().min(1).max(100).parse(fields.name);
            if (!supported())
              throw new DOMException("Unsupported", "NotSupportedError");
            await sudo(fields.password);
            const start = await read(
              api.POST("/api/v1/user/webauthn/register/start"),
            );
            const publicKey = PublicKeyCredential.parseCreationOptionsFromJSON(
              start.public_key as PublicKeyCredentialCreationOptionsJSON,
            );
            const credential = serialize(
              await navigator.credentials.create({ publicKey }),
            );
            await read(
              api.POST("/api/v1/user/webauthn/register/finish", {
                body: { credential, name },
              }),
            );
            await refresh();
          }}
        >
          <Field label="Passkey name">
            <Input name="name" required maxLength={100} />
          </Field>
          <CurrentPassword />
        </Form>
      ) : (
        <Button
          variant="outline"
          onClick={() => {
            setEditing("new");
          }}
        >
          Register a passkey
        </Button>
      )}
      {editing !== undefined && (
        <Button
          variant="ghost"
          onClick={() => {
            setEditing(undefined);
          }}
        >
          Cancel
        </Button>
      )}
    </Panel>
  );
}
