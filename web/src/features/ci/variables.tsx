"use client";
import { useState } from "react";
import Link from "next/link";
import * as Dialog from "@radix-ui/react-dialog";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Copy, Eye, Pencil, Plus, X } from "lucide-react";
import { toast } from "sonner";
import { z } from "zod";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import {
  Alert,
  describeFailure,
  Form,
  Panel,
  Retry,
} from "@/features/shared/form";
import { PasswordField, typedPassword } from "@/features/auth/sudo";
import { Loading } from "@/components/ui/spinner";
import { useHydrated } from "@/features/shared/hydrated";
import { readAll } from "@/features/issues/model";
import { api, ApiFailure, complete, read, type Models } from "@/lib/api/client";
import { maskableProblem, VARIABLE_KEY, type CiVariable } from "./model";

export type VariableScope =
  | { kind: "project"; id: number }
  | { kind: "group"; id: number }
  | { kind: "instance" };

const scopeKey = (scope: VariableScope) =>
  [
    "ci",
    "variables",
    scope.kind,
    scope.kind === "instance" ? 0 : scope.id,
  ] as const;

function list(scope: VariableScope) {
  return readAll<CiVariable>((cursor) => {
    const query = cursor ? { after: cursor } : undefined;
    if (scope.kind === "project")
      return api.GET("/api/v1/projects/{id}/variables", {
        params: { path: { id: String(scope.id) }, query },
      });
    if (scope.kind === "group")
      return api.GET("/api/v1/groups/{id}/variables", {
        params: { path: { id: String(scope.id) }, query },
      });
    return api.GET("/api/v1/admin/ci/variables", { params: { query } });
  });
}

function listInherited(project: number) {
  return readAll<Models["InheritedCiVariable"]>((cursor) =>
    api.GET("/api/v1/projects/{id}/inherited_variables", {
      params: {
        path: { id: String(project) },
        query: cursor ? { after: cursor } : undefined,
      },
    }),
  );
}

function create(scope: VariableScope, body: Models["CiVariableInput"]) {
  if (scope.kind === "project")
    return read(
      api.POST("/api/v1/projects/{id}/variables", {
        params: { path: { id: String(scope.id) } },
        body,
      }),
    );
  if (scope.kind === "group")
    return read(
      api.POST("/api/v1/groups/{id}/variables", {
        params: { path: { id: String(scope.id) } },
        body,
      }),
    );
  return read(api.POST("/api/v1/admin/ci/variables", { body }));
}

function update(
  scope: VariableScope,
  variable: CiVariable,
  body: Models["CiVariableUpdate"],
) {
  const query = { environment_scope: variable.environment_scope };
  if (scope.kind === "project")
    return read(
      api.PUT("/api/v1/projects/{id}/variables/{key}", {
        params: { path: { id: String(scope.id), key: variable.key }, query },
        body,
      }),
    );
  if (scope.kind === "group")
    return read(
      api.PUT("/api/v1/groups/{id}/variables/{key}", {
        params: { path: { id: String(scope.id), key: variable.key }, query },
        body,
      }),
    );
  return read(
    api.PUT("/api/v1/admin/ci/variables/{key}", {
      params: { path: { key: variable.key } },
      body,
    }),
  );
}

function remove(scope: VariableScope, variable: CiVariable) {
  const query = { environment_scope: variable.environment_scope };
  if (scope.kind === "project")
    return complete(
      api.DELETE("/api/v1/projects/{id}/variables/{key}", {
        params: { path: { id: String(scope.id), key: variable.key }, query },
      }),
    );
  if (scope.kind === "group")
    return complete(
      api.DELETE("/api/v1/groups/{id}/variables/{key}", {
        params: { path: { id: String(scope.id), key: variable.key }, query },
      }),
    );
  return complete(
    api.DELETE("/api/v1/admin/ci/variables/{key}", {
      params: { path: { key: variable.key } },
    }),
  );
}

/** Where a value is stored; a group variable of a project is revealed at its group. */
type RevealTarget = { kind: "project" | "group"; id: number | string };

function reveal(target: RevealTarget, variable: CiVariable, password: string) {
  const options = {
    params: {
      path: { id: String(target.id), key: variable.key },
      query: { environment_scope: variable.environment_scope },
    },
    body: { password },
  };
  return read(
    target.kind === "project"
      ? api.POST("/api/v1/projects/{id}/variables/{key}/reveal", options)
      : api.POST("/api/v1/groups/{id}/variables/{key}/reveal", options),
  );
}

export type VariableDraft = {
  key: string;
  value: string;
  variable_type: "env_var" | "file";
  environment_scope: string;
  protected: boolean;
  masked: boolean;
  /** "Expand variable reference" is the opposite of `raw`. */
  expand: boolean;
  description: string;
};

/**
 * Validates the variable form like the server does (docs/API.md, Variables).
 * `editing`: an empty value keeps the stored one.
 */
export function variableSchema(editing: boolean) {
  return z
    .object({
      key: z
        .string()
        .regex(
          VARIABLE_KEY,
          "Keys can contain only letters, digits and “_” (at most 255 characters).",
        ),
      value: z
        .string()
        .max(10000, "Values can have at most 10,000 characters."),
      variable_type: z.enum(["env_var", "file"]),
      environment_scope: z
        .string()
        .trim()
        .min(1, "Enter an environment scope, or * for all.")
        .max(255),
      protected: z.boolean(),
      masked: z.boolean(),
      expand: z.boolean(),
      description: z.string().max(255),
    })
    .superRefine((draft, context) => {
      if (!editing && draft.value === "")
        context.addIssue({
          code: "custom",
          path: ["value"],
          message: "Enter a value.",
        });
      if (draft.masked && draft.value !== "") {
        const problem = maskableProblem(draft.value, !draft.expand);
        if (problem)
          context.addIssue({
            code: "custom",
            path: ["value"],
            message: problem,
          });
      }
    });
}

/**
 * Shows one value after the person typed their password. It is asked for every time,
 * also in sudo mode, and the value lives only in this dialog: closing it forgets it.
 */
function RevealDialog({
  target,
  variable,
  onClose,
}: {
  target: RevealTarget;
  variable: CiVariable;
  onClose: () => void;
}) {
  const [value, setValue] = useState<string>();
  const [copied, setCopied] = useState(false);
  return (
    <Dialog.Root
      open
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content
          className="fixed top-1/2 left-1/2 z-50 grid max-h-[92dvh] w-[min(94vw,34rem)] -translate-x-1/2 -translate-y-1/2 grid-cols-[minmax(0,1fr)] gap-4 overflow-y-auto rounded-xl border border-line bg-panel p-6 shadow-xl"
          onOpenAutoFocus={(event) => {
            const input = (
              event.target as HTMLElement
            ).querySelector<HTMLElement>("input[type=password]");
            if (!input) return;
            event.preventDefault();
            input.focus();
          }}
        >
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold wrap-anywhere">
              {value === undefined ? "Reveal value of " : "Value of "}
              <code className="font-mono">{variable.key}</code>
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="text-sm text-muted">
            {value === undefined
              ? "Enter the password of your account to see the value. This is recorded in the audit log."
              : "Anybody who can see your screen can read it. It is hidden again when you close this window."}
          </Dialog.Description>
          {value === undefined ? (
            <Form
              submit="Reveal value"
              label={"Reveal value of " + variable.key}
              describe={(failure) =>
                failure instanceof ApiFailure && failure.status === 404
                  ? "This variable no longer exists. Reload the page."
                  : undefined
              }
              onSave={async (fields) => {
                const answer = await reveal(
                  target,
                  variable,
                  typedPassword(fields.password),
                );
                setValue(answer.value);
              }}
            >
              <PasswordField hint="You are asked every time you reveal a value." />
            </Form>
          ) : (
            <>
              {value === "" ? (
                <p className="text-muted">The value is empty.</p>
              ) : (
                <pre
                  tabIndex={0}
                  aria-label={"Value of " + variable.key}
                  className="max-h-80 overflow-auto rounded-lg border border-line bg-zinc-100 p-3 font-mono text-sm whitespace-pre-wrap wrap-anywhere dark:bg-zinc-900"
                >
                  {value}
                </pre>
              )}
              <div className="flex flex-wrap gap-2">
                {value !== "" && (
                  <Button
                    type="button"
                    autoFocus
                    onClick={() => {
                      void navigator.clipboard.writeText(value).then(
                        () => {
                          setCopied(true);
                          setTimeout(() => {
                            setCopied(false);
                          }, 2000);
                        },
                        () => {
                          toast.error("Select the value and copy it manually.");
                        },
                      );
                    }}
                  >
                    {copied ? <Check /> : <Copy />}
                    {copied ? "Copied" : "Copy value"}
                  </Button>
                )}
                <Dialog.Close asChild>
                  <Button
                    type="button"
                    variant="outline"
                    autoFocus={value === ""}
                  >
                    Close
                  </Button>
                </Dialog.Close>
              </div>
            </>
          )}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function VariableDialog({
  scope,
  variable,
  open,
  onOpenChange,
}: {
  scope: VariableScope;
  variable?: CiVariable;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const client = useQueryClient();
  const hydrated = useHydrated();
  const editing = variable !== undefined;
  const [draft, setDraft] = useState<VariableDraft>(() => ({
    key: variable?.key ?? "",
    value: "",
    variable_type: variable?.variable_type === "file" ? "file" : "env_var",
    environment_scope: variable?.environment_scope ?? "*",
    protected: variable?.protected ?? false,
    masked: variable?.masked ?? false,
    expand: variable ? !variable.raw : true,
    description: variable?.description ?? "",
  }));
  const [errors, setErrors] = useState<
    Partial<Record<keyof VariableDraft, string>>
  >({});
  const [failure, setFailure] = useState("");
  const [confirmDelete, setConfirmDelete] = useState(false);
  const set = <K extends keyof VariableDraft>(
    key: K,
    value: VariableDraft[K],
  ) => {
    setDraft((current) => ({ ...current, [key]: value }));
  };
  const done = (message: string) => {
    toast.success(message);
    void client.invalidateQueries({ queryKey: scopeKey(scope) });
    onOpenChange(false);
  };
  const save = useMutation({
    mutationFn: async (value: VariableDraft) => {
      const common = {
        variable_type: value.variable_type,
        protected: value.protected,
        masked: value.masked,
        raw: !value.expand,
        description: value.description || null,
        ...(scope.kind === "instance"
          ? {}
          : { environment_scope: value.environment_scope.trim() }),
      };
      return editing
        ? update(scope, variable, {
            ...common,
            ...(value.value !== "" ? { value: value.value } : {}),
          })
        : create(scope, { key: value.key, value: value.value, ...common });
    },
    onSuccess: (saved) => {
      done(
        editing
          ? "Variable " + saved.key + " updated."
          : "Variable " + saved.key + " added.",
      );
    },
    onError: (error) => {
      setFailure(
        error instanceof ApiFailure && error.status === 409
          ? "A variable with this key and environment scope already exists."
          : error instanceof ApiFailure && error.status === 400
            ? (error.detail ??
              "Check the key and value. Masked values must meet the masking requirements.")
            : describeFailure(error),
      );
    },
  });
  const destroy = useMutation({
    mutationFn: () => (variable ? remove(scope, variable) : Promise.resolve()),
    onSuccess: () => {
      done("Variable " + (variable?.key ?? "") + " deleted.");
    },
    onError: (error) => {
      setFailure(describeFailure(error));
    },
  });
  const field =
    "h-10 w-full rounded-lg border border-zinc-300 bg-panel px-3 dark:border-zinc-600";
  return (
    <Dialog.Root open={open} onOpenChange={onOpenChange}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[92dvh] w-[min(94vw,34rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-y-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-start justify-between gap-3">
            <Dialog.Title className="text-lg font-semibold">
              {editing ? "Edit variable" : "Add variable"}
            </Dialog.Title>
            <Dialog.Close aria-label="Close">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="sr-only">
            Variables are passed to jobs. Values are stored encrypted.
          </Dialog.Description>
          <form
            method="post"
            noValidate
            className="grid gap-4"
            onSubmit={(event) => {
              event.preventDefault();
              setFailure("");
              const parsed = variableSchema(editing).safeParse(draft);
              if (!parsed.success) {
                const next: Partial<Record<keyof VariableDraft, string>> = {};
                for (const issue of parsed.error.issues) {
                  const name = issue.path[0] as keyof VariableDraft;
                  next[name] ??= issue.message;
                }
                setErrors(next);
                return;
              }
              setErrors({});
              save.mutate(draft);
            }}
          >
            <label className="grid gap-1.5">
              <span className="font-medium">Type</span>
              <Select
                value={draft.variable_type}
                onChange={(event) => {
                  set(
                    "variable_type",
                    event.target.value === "file" ? "file" : "env_var",
                  );
                }}
              >
                <option value="env_var">Variable (default)</option>
                <option value="file">File</option>
              </Select>
            </label>
            {scope.kind !== "instance" && (
              <label className="grid gap-1.5">
                <span className="font-medium">Environments</span>
                <Input
                  value={draft.environment_scope}
                  aria-invalid={!!errors.environment_scope}
                  aria-describedby="variable-scope-hint"
                  className="font-mono"
                  onChange={(event) => {
                    set("environment_scope", event.target.value);
                  }}
                />
                <span id="variable-scope-hint" className="text-xs text-muted">
                  {errors.environment_scope ?? "* applies to all environments."}
                </span>
              </label>
            )}
            <fieldset className="grid gap-2">
              <legend className="mb-1 font-medium">Flags</legend>
              <label className="flex items-start gap-2">
                <input
                  type="checkbox"
                  className="mt-1 size-4 accent-indigo-600"
                  checked={draft.protected}
                  onChange={(event) => {
                    set("protected", event.target.checked);
                  }}
                />
                <span>
                  Protect variable
                  <span className="block text-xs text-muted">
                    Export only to pipelines that run on protected branches and
                    tags.
                  </span>
                </span>
              </label>
              <label className="flex items-start gap-2">
                <input
                  type="checkbox"
                  className="mt-1 size-4 accent-indigo-600"
                  checked={draft.masked}
                  onChange={(event) => {
                    set("masked", event.target.checked);
                  }}
                />
                <span>
                  Mask variable
                  <span className="block text-xs text-muted">
                    Hidden in job logs. Requires at least 8 characters on one
                    line without spaces.
                  </span>
                </span>
              </label>
              <label className="flex items-start gap-2">
                <input
                  type="checkbox"
                  className="mt-1 size-4 accent-indigo-600"
                  checked={draft.expand}
                  onChange={(event) => {
                    set("expand", event.target.checked);
                  }}
                />
                <span>
                  Expand variable reference
                  <span className="block text-xs text-muted">
                    $ is treated as the start of a reference to another
                    variable.
                  </span>
                </span>
              </label>
            </fieldset>
            <label className="grid gap-1.5">
              <span className="font-medium">Description (optional)</span>
              <Input
                value={draft.description}
                maxLength={255}
                onChange={(event) => {
                  set("description", event.target.value);
                }}
              />
            </label>
            <label className="grid gap-1.5">
              <span className="font-medium">Key</span>
              <Input
                value={draft.key}
                readOnly={editing}
                aria-invalid={!!errors.key}
                aria-describedby="variable-key-hint"
                spellCheck={false}
                autoComplete="off"
                maxLength={255}
                className="font-mono read-only:opacity-70"
                onChange={(event) => {
                  set("key", event.target.value);
                }}
              />
              {errors.key && (
                <span
                  id="variable-key-hint"
                  className="text-xs text-red-700 dark:text-red-400"
                >
                  {errors.key}
                </span>
              )}
            </label>
            <label className="grid gap-1.5">
              <span className="font-medium">
                {editing ? "Replace value" : "Value"}
              </span>
              <textarea
                value={draft.value}
                rows={3}
                spellCheck={false}
                autoComplete="off"
                aria-invalid={!!errors.value}
                aria-describedby="variable-value-hint"
                placeholder={editing ? "•••••••• (unchanged)" : undefined}
                className={field + " h-auto py-2 font-mono text-sm"}
                onChange={(event) => {
                  set("value", event.target.value);
                }}
              />
              <span
                id="variable-value-hint"
                className={
                  errors.value
                    ? "text-xs text-red-700 dark:text-red-400"
                    : "text-xs text-muted"
                }
              >
                {errors.value ??
                  (editing
                    ? "Leave this empty to keep the current value."
                    : scope.kind === "instance"
                      ? "Stored encrypted and never shown again after saving."
                      : "Stored encrypted. Maintainers can reveal it with their password.")}
              </span>
            </label>
            {failure && <Alert>{failure}</Alert>}
            <div className="flex flex-wrap items-center gap-2">
              <Button type="submit" disabled={!hydrated || save.isPending}>
                {save.isPending
                  ? "Saving…"
                  : editing
                    ? "Save changes"
                    : "Add variable"}
              </Button>
              <Dialog.Close asChild>
                <Button type="button" variant="outline">
                  Cancel
                </Button>
              </Dialog.Close>
              {editing &&
                (confirmDelete ? (
                  <Button
                    type="button"
                    className="ml-auto bg-red-600 hover:bg-red-700"
                    disabled={destroy.isPending}
                    onClick={() => {
                      destroy.mutate();
                    }}
                  >
                    Confirm deletion
                  </Button>
                ) : (
                  <Button
                    type="button"
                    variant="outline"
                    className="ml-auto text-red-700 dark:text-red-400"
                    onClick={() => {
                      setConfirmDelete(true);
                    }}
                  >
                    Delete variable
                  </Button>
                ))}
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function Flag({ children }: { children: string }) {
  return (
    <span className="rounded-full border border-line px-2 text-xs leading-5 text-muted">
      {children}
    </span>
  );
}

type Inherited = Models["InheritedCiVariable"];
const variableId = (v: Pick<CiVariable, "key" | "environment_scope">) =>
  v.key + "\u0000" + v.environment_scope;

/**
 * Group variables, closest group first, each with whether the project or a closer
 * group defines the same key and environment scope.
 */
export function inheritedRows(own: CiVariable[], inherited: Inherited[]) {
  const seen = new Set(own.map(variableId));
  const depth = (v: Inherited) => v.group_path.split("/").length;
  return inherited
    .toSorted((a, b) => depth(b) - depth(a))
    .map((variable) => {
      const overridden = seen.has(variableId(variable));
      seen.add(variableId(variable));
      return { variable, overridden };
    });
}

/** GitLab's CI/CD variables table for a project, a group or the instance. */
export function Variables({
  scope,
  editable = true,
}: {
  scope: VariableScope;
  editable?: boolean;
}) {
  const variables = useQuery({
    queryKey: scopeKey(scope),
    queryFn: async () => {
      const [own, inherited] = await Promise.all([
        list(scope),
        scope.kind === "project" ? listInherited(scope.id) : [],
      ]);
      return [
        ...own.map((variable) => ({
          variable,
          group: undefined,
          overridden: false,
          revealAt: scope.kind === "instance" ? undefined : scope,
        })),
        ...inheritedRows(own, inherited).map((row) => ({
          ...row,
          group: row.variable.group_path,
          revealAt: row.variable.can_reveal
            ? { kind: "group" as const, id: row.variable.group_path }
            : undefined,
        })),
      ];
    },
  });
  const [dialog, setDialog] = useState<{
    variable?: CiVariable;
    nonce: number;
  }>();
  const [revealing, setRevealing] = useState<{
    target: RevealTarget;
    variable: CiVariable;
  }>();
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm text-muted">
          Variables store information, like passwords and secret keys, that you
          can use in job scripts.{" "}
          {scope.kind === "project"
            ? "Project variables apply to every job of this project."
            : scope.kind === "group"
              ? "Group variables apply to every project of this group and its subgroups."
              : "Instance variables apply to every project."}
        </p>
        {editable && (
          <Button
            variant="outline"
            onClick={() => {
              setDialog({ nonce: Date.now() });
            }}
          >
            <Plus />
            Add variable
          </Button>
        )}
      </div>
      {variables.isPending ? (
        <Loading />
      ) : variables.isError ? (
        <Retry error={variables.error} refetch={variables.refetch} />
      ) : variables.data.length ? (
        <Panel className="relative overflow-x-auto p-0 sm:p-0">
          <table className="w-full min-w-[36rem] text-sm">
            <caption className="sr-only">CI/CD variables</caption>
            <thead className="border-b border-line text-left text-xs text-muted">
              <tr>
                <th className="p-3 font-semibold">Key</th>
                <th className="p-3 font-semibold">Value</th>
                {scope.kind !== "instance" && (
                  <th className="p-3 font-semibold">Environments</th>
                )}
                <th className="p-3">
                  <span className="sr-only">Actions</span>
                </th>
              </tr>
            </thead>
            <tbody className="divide-y divide-line">
              {variables.data.map(
                ({ variable, group, overridden, revealAt }) => (
                  <tr key={(group ?? "") + "\u0000" + variableId(variable)}>
                    <td className="p-3">
                      <div className="grid gap-1">
                        <code className="font-mono font-semibold wrap-anywhere">
                          {variable.key}
                        </code>
                        {variable.description && (
                          <span className="text-xs text-muted">
                            {variable.description}
                          </span>
                        )}
                        <span className="flex flex-wrap items-center gap-1">
                          {group && <Flag>Group</Flag>}
                          {overridden && <Flag>Overridden</Flag>}
                          {variable.variable_type === "file" && (
                            <Flag>File</Flag>
                          )}
                          {variable.protected && <Flag>Protected</Flag>}
                          {variable.masked && <Flag>Masked</Flag>}
                          {!variable.raw && <Flag>Expanded</Flag>}
                          {group && (
                            <Link
                              className="text-xs text-accent wrap-anywhere hover:underline"
                              href={"/" + group + "/-/settings/ci_cd"}
                            >
                              {group}
                            </Link>
                          )}
                        </span>
                      </div>
                    </td>
                    <td className="p-3 font-mono text-muted">
                      <span className="flex items-center gap-1">
                        <span aria-label="Value hidden">•••••</span>
                        {revealAt && (
                          <Button
                            variant="ghost"
                            size="icon"
                            title="Reveal value"
                            aria-label={"Reveal value of " + variable.key}
                            onClick={() => {
                              setRevealing({ target: revealAt, variable });
                            }}
                          >
                            <Eye />
                          </Button>
                        )}
                      </span>
                    </td>
                    {scope.kind !== "instance" && (
                      <td className="p-3 font-mono text-xs">
                        {variable.environment_scope}
                      </td>
                    )}
                    <td className="p-3 text-right">
                      {editable && !group && (
                        <Button
                          variant="ghost"
                          size="icon"
                          aria-label={"Edit variable " + variable.key}
                          onClick={() => {
                            setDialog({ variable, nonce: Date.now() });
                          }}
                        >
                          <Pencil />
                        </Button>
                      )}
                    </td>
                  </tr>
                ),
              )}
            </tbody>
          </table>
        </Panel>
      ) : (
        <Panel className="py-8 text-center text-muted">
          There are no variables yet.
        </Panel>
      )}
      {revealing && (
        <RevealDialog
          target={revealing.target}
          variable={revealing.variable}
          onClose={() => {
            setRevealing(undefined);
          }}
        />
      )}
      {dialog && (
        <VariableDialog
          key={dialog.nonce}
          scope={scope}
          variable={dialog.variable}
          open
          onOpenChange={(open) => {
            if (!open) setDialog(undefined);
          }}
        />
      )}
    </div>
  );
}
