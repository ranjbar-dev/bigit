"use client";
import { useState, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Copy } from "lucide-react";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { CurrentPassword, sudo } from "@/features/auth/sudo";
import {
  describeFailure,
  Field,
  Form,
  Panel,
  Retry,
  Section,
} from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { LoadMore, usePages } from "@/features/shared/pages";
import { api, ApiFailure, complete, read, type Models } from "@/lib/api/client";

export const MCP_KEY = ["mcp"];
type Settings = Models["McpSettings"];
type Token = Models["McpToken"];
type Permission = Models["McpPermission"];

/** One address or CIDR block per line (commas work too); duplicates are dropped. */
export function parseAddresses(text: string) {
  return [
    ...new Set(
      text
        .split(/[\s,;]+/)
        .map((entry) => entry.trim())
        .filter(Boolean),
    ),
  ];
}

const address = /^[0-9a-f:.]+(\/\d{1,3})?$/i;
const resourceIds = z
  .array(z.int().positive())
  .max(5000, "Select at most 5,000 projects and 5,000 groups.")
  .nullable();
export const tokenSchema = z.object({
  name: z.string().trim().min(1, "Enter a name.").max(128),
  access: z
    .object({ project_ids: resourceIds, group_ids: resourceIds })
    .optional(),
  permissions: z.array(z.string()).min(1, "Choose at least one permission."),
  allowed_ips: z
    .array(
      z
        .string()
        .regex(address, "Enter IP addresses or CIDR blocks, one per line."),
    )
    .min(1, "Enter at least one IP address. The token works only from there.")
    .max(50, "Use at most 50 addresses."),
});
/** An empty date means a token that never expires (`null`). */
export const expirySchema = z.union([
  z.literal("").transform(() => null),
  z.iso
    .date("Select an expiration date, or leave it empty.")
    .transform((value) => value + "T00:00:00Z")
    .refine(
      (value) =>
        Date.parse(value) > Date.now() &&
        Date.parse(value) <= Date.now() + 365 * 86400000,
      "Select a date within the next 365 days, or leave it empty.",
    ),
]);

function describe(error: unknown) {
  if (error instanceof ApiFailure && error.status === 400)
    return "Check the selected resources, IP addresses and date. IPv4 blocks can be at most as wide as /8, IPv6 blocks /32.";
  if (error instanceof ApiFailure && error.status === 404)
    return "The token or a selected project or group is no longer available. To reset a list, check and then uncheck its All option.";
  if (error instanceof ApiFailure && error.status === 409)
    return "You have too many MCP tokens. Revoke one you no longer use.";
  return describeFailure(error);
}

/** The permissions under their headings, in the server's order. */
export function permissionGroups(permissions: Permission[]) {
  const groups = new Map<string, Permission[]>();
  for (const permission of permissions)
    groups.set(permission.group, [
      ...(groups.get(permission.group) ?? []),
      permission,
    ]);
  return [...groups];
}

/** User settings > MCP server: tokens for Claude, Codex and other AI clients. */
export function McpTokens() {
  const [adding, setAdding] = useState(false);
  const [issued, setIssued] = useState<string>();
  const settings = useQuery({
    queryKey: MCP_KEY,
    queryFn: () => read(api.GET("/api/v1/user/mcp")),
  });
  const data = settings.data;
  return (
    <Section
      title="MCP server"
      description="Let AI clients such as Claude Code and Codex work with BGit for you."
      actions={
        data && !issued ? (
          <Button
            variant={adding ? "outline" : "default"}
            onClick={() => {
              setAdding(!adding);
            }}
          >
            {adding ? "Close" : "Add new token"}
          </Button>
        ) : undefined
      }
    >
      <Panel className="grid gap-2">
        <p>
          A token acts as you. It can never do more than you can, and only what
          you allow below. It works only from the IP addresses you list, and
          never for administration, passwords, keys or tokens.
        </p>
        <p className="text-muted">
          The client reads what you can read, including private projects and
          confidential issues, and sends it to its AI provider.
        </p>
      </Panel>
      {settings.isPending ? (
        <Loading />
      ) : settings.isError ? (
        <Retry error={settings.error} refetch={settings.refetch} />
      ) : data ? (
        <>
          {issued && (
            <Issued
              token={issued}
              url={data.url}
              onDone={() => {
                setIssued(undefined);
              }}
            />
          )}
          {adding && !issued && (
            <Editor
              settings={data}
              onDone={(token) => {
                setIssued(token);
                setAdding(false);
              }}
            />
          )}
          <Panel className="p-0 sm:p-0">
            <h2 className="border-b border-line p-4 font-semibold">
              Active tokens
            </h2>
            {data.tokens.length ? (
              <ul aria-label="MCP tokens" className="divide-y divide-line">
                {data.tokens.map((token) => (
                  <Row key={token.id} token={token} settings={data} />
                ))}
              </ul>
            ) : (
              <p className="p-4 text-muted">No MCP tokens yet.</p>
            )}
          </Panel>
        </>
      ) : null}
    </Section>
  );
}

function CopyBlock({
  label,
  text,
  children,
}: {
  label: string;
  text: string;
  /** A note below the text. */
  children?: ReactNode;
}) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="grid min-w-0 gap-1.5">
      <h3 className="font-medium">{label}</h3>
      <div className="flex min-w-0 items-start gap-2">
        <pre
          aria-label={label}
          className="min-w-0 flex-1 overflow-x-auto rounded-lg border border-line p-3 font-mono text-xs select-all"
        >
          {text}
        </pre>
        <Button
          variant="outline"
          size="icon"
          aria-label={"Copy: " + label}
          onClick={() => {
            void navigator.clipboard.writeText(text).then(
              () => {
                setCopied(true);
              },
              () => {
                toast.error("Select the text and copy it manually.");
              },
            );
          }}
        >
          {copied ? <Check /> : <Copy />}
        </Button>
      </div>
      {children && <p className="text-muted">{children}</p>}
    </div>
  );
}

function Issued({
  token,
  url,
  onDone,
}: {
  token: string;
  url: string;
  onDone: () => void;
}) {
  return (
    <Panel className="grid gap-5">
      <div className="grid gap-1.5">
        <h2 className="text-base font-semibold">Save your token now</h2>
        <p className="text-muted">
          You won’t be able to view it again. Anyone who has it and one of its
          IP addresses can act as you.
        </p>
      </div>
      <CopyBlock label="Token" text={token} />
      <CopyBlock
        label="Claude Code"
        text={
          "claude mcp add --scope user --transport http bgit " +
          url +
          ' --header "Authorization: Bearer ' +
          token +
          '"'
        }
      >
        Run it once, in any folder. BGit is then available in all your projects
        on this computer. If you added it to a single project before, first run{" "}
        <code className="font-mono text-xs">
          claude mcp remove --scope local bgit
        </code>{" "}
        in that project.
      </CopyBlock>
      <CopyBlock
        label="Codex: add to ~/.codex/config.toml, and set BGIT_MCP_TOKEN to the token"
        text={
          "[mcp_servers.bgit]\n" +
          'url = "' +
          url +
          '"\n' +
          'bearer_token_env_var = "BGIT_MCP_TOKEN"'
        }
      >
        This file applies to all your projects.
      </CopyBlock>
      <Button className="justify-self-start" onClick={onDone}>
        Done
      </Button>
    </Panel>
  );
}

/** Create a token or change its settings. */
function Editor({
  settings,
  token,
  onDone,
}: {
  settings: Settings;
  token?: Token;
  /** Receives the secret of a new token. */
  onDone: (secret?: string) => void;
}) {
  const client = useQueryClient();
  const [draft, setDraft] = useState<Token["access"]>();
  const access = draft ??
    token?.access ?? { project_ids: null, group_ids: null };
  const projects = usePages<Models["Project"]>(["project", "list"], (query) =>
    api.GET("/api/v1/projects", { params: { query } }),
  );
  const groups = usePages<Models["Group"]>(["group", "list"], (query) =>
    api.GET("/api/v1/groups", { params: { query } }),
  );
  const resources = [
    ["project_ids", "projects", projects],
    ["group_ids", "groups", groups],
  ] as const;
  const [on, setOn] = useState(
    () =>
      new Set(
        token?.permissions ??
          settings.available_permissions
            .filter((permission) => !permission.write)
            .map((permission) => permission.key),
      ),
  );
  const set = (keys: string[], value: boolean) => {
    setOn((before) => {
      const next = new Set(before);
      for (const key of keys)
        if (value) next.add(key);
        else next.delete(key);
      return next;
    });
  };
  const all = settings.available_permissions;
  return (
    <Panel>
      <Form
        submit={token ? "Save changes" : "Create token"}
        describe={describe}
        className="justify-items-start gap-6 [&>*]:w-full [&>button]:w-auto"
        onSave={async (fields) => {
          const body = tokenSchema.parse({
            name: fields.name,
            ...(token && !draft ? {} : { access }),
            permissions: [...on],
            allowed_ips: parseAddresses(
              typeof fields.allowed_ips === "string" ? fields.allowed_ips : "",
            ),
          });
          if (token) {
            await sudo(fields.password);
            await complete(
              api.PUT("/api/v1/user/mcp/tokens/{id}", {
                params: { path: { id: token.id } },
                body,
              }),
            );
            toast.success("MCP token saved");
            onDone();
          } else {
            const expires_at = expirySchema.parse(fields.expires_at);
            await sudo(fields.password);
            const result = await read(
              api.POST("/api/v1/user/mcp/tokens", {
                body: { ...body, expires_at },
              }),
            );
            onDone(result.token);
          }
          await client.invalidateQueries({ queryKey: MCP_KEY });
        }}
      >
        <Field label="Token name">
          <Input
            name="name"
            required
            maxLength={128}
            defaultValue={token?.name}
            placeholder="Claude on my laptop"
          />
        </Field>
        <Field
          label="Allowed IP addresses"
          hint={
            "Required. One address or CIDR block per line. You are connecting from " +
            settings.current_ip +
            "."
          }
        >
          <textarea
            name="allowed_ips"
            required
            rows={3}
            spellCheck={false}
            autoComplete="off"
            defaultValue={
              token ? token.allowed_ips.join("\n") : settings.current_ip
            }
            className="w-full rounded-lg border border-zinc-300 bg-panel px-3 py-2 font-mono text-xs dark:border-zinc-600"
          />
        </Field>
        <fieldset className="grid gap-4">
          <legend className="mb-2 font-medium">Resources</legend>
          <p className="text-muted">
            All includes future projects and groups. Uncheck either box to
            choose individual items. Leave a list empty to allow none. Selecting
            a group doesn’t select its projects or subgroups. Changes to group
            variables can still affect any project that inherits them.
          </p>
          <div className="grid gap-5 md:grid-cols-2">
            {resources.map(([key, name, list]) => {
              const ids = access[key];
              const selected = new Set(ids);
              const choose = (value: number[] | null) => {
                setDraft({ ...access, [key]: value });
              };
              return (
                <div
                  key={key}
                  role="group"
                  aria-label={"Accessible " + name}
                  className="grid content-start gap-2"
                >
                  <label className="flex min-h-6 cursor-pointer items-start gap-3">
                    <input
                      type="checkbox"
                      checked={ids === null}
                      onChange={(event) => {
                        choose(event.currentTarget.checked ? null : []);
                      }}
                      className="mt-0.5 size-4 shrink-0 accent-indigo-600"
                    />
                    <span className="font-semibold">All {name}</span>
                  </label>
                  {ids !== null && (
                    <>
                      <p className="text-muted">{ids.length} selected</p>
                      {list.isPending ? (
                        <Loading />
                      ) : list.isError ? (
                        <Retry error={list.error} refetch={list.refetch} />
                      ) : !list.items.length ? (
                        <p className="text-muted">No {name} available.</p>
                      ) : (
                        list.items.map(({ id, full_path }) => (
                          <label
                            key={id}
                            className="flex min-h-6 cursor-pointer items-start gap-3"
                          >
                            <input
                              type="checkbox"
                              checked={selected.has(id)}
                              onChange={(event) => {
                                choose(
                                  event.currentTarget.checked
                                    ? [...ids, id]
                                    : ids.filter((value) => value !== id),
                                );
                              }}
                              className="mt-0.5 size-4 shrink-0 accent-indigo-600"
                            />
                            <span className="wrap-anywhere">{full_path}</span>
                          </label>
                        ))
                      )}
                      <LoadMore list={list} />
                    </>
                  )}
                </div>
              );
            })}
          </div>
        </fieldset>
        <fieldset className="grid gap-4">
          <legend className="mb-2 font-medium">Permissions</legend>
          <div className="flex flex-wrap gap-4">
            <button
              type="button"
              className="min-h-6 cursor-pointer text-xs text-accent underline"
              onClick={() => {
                setOn(new Set(all.filter((p) => !p.write).map((p) => p.key)));
              }}
            >
              Read only
            </button>
            <button
              type="button"
              className="min-h-6 cursor-pointer text-xs text-accent underline"
              onClick={() => {
                setOn(new Set(all.map((p) => p.key)));
              }}
            >
              Everything you can do here
            </button>
          </div>
          <div className="grid gap-5 md:grid-cols-2">
            {permissionGroups(all).map(([group, permissions]) => (
              <div
                key={group}
                role="group"
                aria-label={group}
                className="grid content-start gap-2"
              >
                <span aria-hidden="true" className="font-semibold">
                  {group}
                </span>
                {permissions.map(({ key, label, write }) => (
                  <label
                    key={key}
                    className="flex min-h-6 cursor-pointer items-start gap-3"
                  >
                    <input
                      type="checkbox"
                      checked={on.has(key)}
                      onChange={(event) => {
                        set([key], event.currentTarget.checked);
                      }}
                      className="mt-0.5 size-4 shrink-0 accent-indigo-600"
                    />
                    <span>
                      {label}
                      {write && (
                        <span className="ml-2 rounded-full border border-amber-500/40 px-2 py-0.5 text-xs text-amber-800 dark:text-amber-300">
                          Makes changes
                        </span>
                      )}
                    </span>
                  </label>
                ))}
              </div>
            ))}
          </div>
        </fieldset>
        {!token && (
          <Field
            label="Expiration date (optional)"
            hint="Expires at midnight UTC, within 365 days. Leave empty for a token that never expires: it works until you revoke it."
          >
            <Input type="date" name="expires_at" />
          </Field>
        )}
        <CurrentPassword />
      </Form>
    </Panel>
  );
}

function accessSummary(ids: number[] | null, name: string) {
  if (ids?.length === 1) return "1 " + name;
  return (ids ? String(ids.length) : "All") + " " + name + "s";
}

function Row({ token, settings }: { token: Token; settings: Settings }) {
  const client = useQueryClient();
  const format = useFormat();
  const [open, setOpen] = useState<"edit" | "revoke">();
  const toggle = (next: "edit" | "revoke") => {
    setOpen(open === next ? undefined : next);
  };
  const labels = new Map(
    settings.available_permissions.map((p) => [p.key, p.label]),
  );
  return (
    <li className="grid gap-3 p-4">
      <div className="flex flex-wrap items-start justify-between gap-4">
        <div className="grid min-w-0 flex-1 gap-1.5 wrap-anywhere">
          <strong className="font-medium">{token.name}</strong>
          <span className="font-mono text-xs text-muted">
            {token.token_prefix}… · {token.allowed_ips.join(", ")}
          </span>
          <span className="text-xs text-muted">
            {accessSummary(token.access.project_ids, "project")} ·{" "}
            {accessSummary(token.access.group_ids, "group")}
          </span>
          <span className="text-xs text-muted">
            {token.permissions.map((key) => labels.get(key) ?? key).join(" · ")}
          </span>
          <span className="text-xs text-muted">
            {token.last_used_at
              ? "Last used " +
                format.dateTime(token.last_used_at) +
                (token.last_used_ip ? " from " + token.last_used_ip : "")
              : "Never used"}{" "}
            ·{" "}
            {token.expires_at
              ? "Expires " + format.dateTime(token.expires_at)
              : "Never expires"}
          </span>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            aria-label={"Edit " + token.name}
            aria-expanded={open === "edit"}
            onClick={() => {
              toggle("edit");
            }}
          >
            {open === "edit" ? "Cancel" : "Edit"}
          </Button>
          <Button
            variant="outline"
            aria-label={"Revoke " + token.name}
            aria-expanded={open === "revoke"}
            onClick={() => {
              toggle("revoke");
            }}
          >
            {open === "revoke" ? "Cancel" : "Revoke"}
          </Button>
        </div>
      </div>
      {open === "edit" && (
        <Editor
          settings={settings}
          token={token}
          onDone={() => {
            setOpen(undefined);
          }}
        />
      )}
      {open === "revoke" && (
        <Form
          submit="Revoke token"
          onSave={async (fields) => {
            await sudo(fields.password);
            await complete(
              api.DELETE("/api/v1/user/mcp/tokens/{id}", {
                params: { path: { id: token.id } },
              }),
            );
            toast.success("MCP token revoked");
            await client.invalidateQueries({ queryKey: MCP_KEY });
          }}
        >
          <p>The AI client using this token loses access immediately.</p>
          <CurrentPassword />
        </Form>
      )}
    </li>
  );
}
