"use client";
import { useState } from "react";
import { api, ApiFailure, complete, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Alert, describeFailure } from "@/features/shared/form";

/** The fields every user action needs, from the list or the user page. */
export type Subject = Pick<
  Models["AdminUser"],
  "id" | "username" | "state" | "is_admin" | "is_bot"
>;
/** The signed-in administrator. */
export type Viewer = { id: number; impersonating: boolean };

export type Action =
  | "block"
  | "unblock"
  | "reset_2fa"
  | "impersonate"
  | "resend_invite"
  | "delete";

export const ACTION_LABELS: Record<Action, string> = {
  block: "Block",
  unblock: "Unblock",
  reset_2fa: "Reset two-factor authentication",
  impersonate: "Impersonate",
  resend_invite: "Resend invitation",
  delete: "Delete user",
};

/**
 * The actions an administrator may take on `user`, in menu order. The server enforces the
 * same rules (and the last-administrator rule) again.
 */
export function actionsFor(user: Subject, viewer: Viewer): Action[] {
  if (user.is_bot) return [];
  const self = user.id === viewer.id;
  const out: Action[] = [];
  if (user.state === "active" && !self) out.push("block");
  if (user.state === "blocked") out.push("unblock");
  if (user.state === "active" && !self) out.push("reset_2fa");
  if (
    user.state === "active" &&
    !user.is_admin &&
    !self &&
    !viewer.impersonating
  )
    out.push("impersonate");
  if (user.state === "pending") out.push("resend_invite");
  if (!self) out.push("delete");
  return out;
}

const QUESTIONS: Record<Exclude<Action, "delete">, string> = {
  block:
    "Blocking signs the user out everywhere and revokes their personal access tokens. They can’t sign in until they are unblocked.",
  unblock: "The user can sign in again.",
  reset_2fa:
    "This removes the authenticator app, recovery codes and passkeys, signs the user out everywhere and revokes their personal access tokens.",
  impersonate:
    "This replaces your administrator session with read-only access until sudo expires, for at most 10 minutes. The action is audited and visible in the user’s sessions. Sign out to end impersonation; you’ll need to sign in again as an administrator.",
  resend_invite:
    "A new invitation link is emailed to the user. Earlier links stop working.",
};

const SUCCESS: Record<Action, string> = {
  block: "blocked",
  unblock: "unblocked",
  reset_2fa: "two-factor authentication reset",
  impersonate: "",
  resend_invite: "invitation sent",
  delete: "deleted",
};

async function run(action: Action, id: number, confirm: string) {
  const path = { params: { path: { id } } };
  switch (action) {
    case "block":
      return complete(api.POST("/api/v1/admin/users/{id}/block", path));
    case "unblock":
      return complete(api.POST("/api/v1/admin/users/{id}/unblock", path));
    case "reset_2fa":
      return complete(api.POST("/api/v1/admin/users/{id}/reset_2fa", path));
    case "impersonate":
      return complete(api.POST("/api/v1/admin/users/{id}/impersonate", path));
    case "resend_invite":
      return complete(api.POST("/api/v1/admin/users/{id}/resend_invite", path));
    case "delete":
      return complete(
        api.DELETE("/api/v1/admin/users/{id}", {
          ...path,
          body: { confirm },
        }),
      );
  }
}

/**
 * The confirmation of one action, shown in place (an `alertdialog` region, not a portal).
 * Deleting asks for the username; a user who is the only Owner of a group can't be
 * deleted, and the reason is shown instead of the button.
 */
export function Confirm({
  user,
  action,
  blockers,
  onDone,
  onCancel,
}: {
  user: Subject;
  action: Action;
  blockers?: Models["AdminDeletionBlocker"][];
  onDone: (message: string) => void | Promise<void>;
  onCancel: () => void;
}) {
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const label = ACTION_LABELS[action];
  const blocked = action === "delete" && (blockers?.length ?? 0) > 0;
  const ready = action !== "delete" || typed === user.username;
  const destructive = action === "delete" || action === "block";
  const submit =
    action === "impersonate"
      ? "Start read-only session"
      : action === "delete"
        ? "Delete user"
        : "Confirm " + label.toLowerCase();
  return (
    <div
      role="alertdialog"
      aria-label={label + " @" + user.username}
      className="grid gap-3 rounded-lg border border-amber-500/50 bg-amber-500/10 p-4"
    >
      <strong className="wrap-anywhere">
        {label} @{user.username}?
      </strong>
      {action === "delete" ? (
        <>
          <p>
            The account, its sessions, tokens, keys, memberships and
            notification settings are removed. Issues, merge requests, comments
            and other contributions stay and are shown as made by the Ghost
            User. This can’t be undone.
          </p>
          {blocked ? (
            <div className="grid gap-1.5">
              <p>
                @{user.username} is the only Owner of the following. Add another
                Owner or transfer them first:
              </p>
              <ul className="list-disc ps-5">
                {blockers?.map((b) => (
                  <li key={b.kind + String(b.id)} className="wrap-anywhere">
                    {b.kind === "group" ? "Group" : "Project"} {b.full_path}
                  </li>
                ))}
              </ul>
            </div>
          ) : (
            <label className="grid gap-1.5">
              <span>
                Type <strong className="font-mono">{user.username}</strong> to
                confirm
              </span>
              <Input
                value={typed}
                autoComplete="off"
                spellCheck={false}
                onChange={(e) => {
                  setTyped(e.target.value);
                }}
              />
            </label>
          )}
        </>
      ) : (
        <p>{QUESTIONS[action]}</p>
      )}
      {error && <Alert>{error}</Alert>}
      <div className="flex flex-wrap gap-2">
        {!blocked && (
          <Button
            type="button"
            disabled={busy || !ready}
            className={destructive ? "bg-red-600 hover:bg-red-700" : undefined}
            onClick={() => {
              setBusy(true);
              setError("");
              void run(action, user.id, typed)
                .then(async () => {
                  if (action === "impersonate") {
                    location.replace("/");
                    return;
                  }
                  await onDone(
                    "@" + user.username + ": " + SUCCESS[action] + ".",
                  );
                })
                .catch((failure: unknown) => {
                  setError(
                    action === "delete" &&
                      failure instanceof ApiFailure &&
                      failure.status === 409
                      ? "This user can’t be deleted now. Open their user page to see what blocks the deletion."
                      : describeFailure(failure),
                  );
                })
                .finally(() => {
                  setBusy(false);
                });
            }}
          >
            {busy ? "Please wait…" : submit}
          </Button>
        )}
        <Button type="button" variant="ghost" onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </div>
  );
}
