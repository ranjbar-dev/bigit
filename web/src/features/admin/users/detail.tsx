"use client";
import { Loading } from "@/components/ui/spinner";
import Link from "next/link";
import { useRouter } from "next/navigation";
import { useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { z } from "zod";
import { api, read, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Field, Form, Panel, Retry } from "@/features/shared/form";
import { NotFound, TimeAgo } from "@/features/issues/components";
import { UserAvatar } from "@/features/profile/avatar";
import { useAccount } from "@/features/auth/account";
import { useFormat } from "@/features/shared/format";
import { ACTION_LABELS, actionsFor, Confirm, type Action } from "./actions";
import { UserBadges, userPath } from "./list";

type Detail = Models["AdminUserDetail"];

const ROLES: Record<number, string> = {
  10: "Guest",
  20: "Reporter",
  30: "Developer",
  40: "Maintainer",
  50: "Owner",
};

/** The admin user page and form, keyed by username (GitLab's URL shape). */
export function useAdminUser(username: string) {
  return useQuery({
    queryKey: ["admin", "user", username],
    queryFn: async () => {
      // People first, then bot accounts (the list keeps them apart).
      for (const bots of [false, true]) {
        const match = (
          await read(
            api.GET("/api/v1/admin/users", {
              params: { query: { username, bots, per_page: 1 } },
            }),
          )
        ).at(0);
        if (match)
          return read(
            api.GET("/api/v1/admin/users/{id}", {
              params: { path: { id: match.id } },
            }),
          );
      }
      return null;
    },
  });
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="grid gap-1 py-2 sm:grid-cols-[14rem_1fr]">
      <dt className="font-medium">{label}</dt>
      <dd className="min-w-0 text-muted wrap-anywhere">{children}</dd>
    </div>
  );
}

function twoFactor(user: Detail) {
  const parts = [
    ...(user.totp_enabled ? ["authenticator app"] : []),
    ...(user.passkeys
      ? [
          user.passkeys === 1
            ? "1 passkey"
            : String(user.passkeys) + " passkeys",
        ]
      : []),
  ];
  return parts.length ? "Enabled (" + parts.join(", ") + ")" : "Disabled";
}

function stateLabel(state: string) {
  return state === "pending"
    ? "Pending (invited)"
    : state.charAt(0).toUpperCase() + state.slice(1);
}

/** `/-/admin/users/<username>`: account, memberships and actions. */
export function UserDetail({ username }: { username: string }) {
  const user = useAdminUser(username);
  const { data: me } = useAccount();
  const format = useFormat();
  const [action, setAction] = useState<Action>();
  const [message, setMessage] = useState("");
  const router = useRouter();
  if (user.error)
    return <Retry heading="User" error={user.error} refetch={user.refetch} />;
  if (user.isPending) return <Loading variant="page" />;
  const u = user.data;
  if (!u) return <NotFound what="user" />;
  const self = u.id === me?.id;
  const choices = actionsFor(u, {
    id: me?.id ?? 0,
    impersonating: Boolean(me?.impersonator_id),
  });
  return (
    <div className="grid min-w-0 gap-6">
      <div className="flex flex-wrap items-center gap-4">
        <UserAvatar user={u} size={64} />
        <div className="grid min-w-0 flex-1 gap-1 wrap-anywhere">
          <h2 className="text-xl font-semibold">{u.name}</h2>
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-muted">@{u.username}</span>
            <UserBadges user={u} self={self} />
          </div>
        </div>
        {!u.is_bot && (
          <Button asChild variant="outline">
            <Link href={userPath(u.username) + "/edit"}>Edit</Link>
          </Button>
        )}
      </div>
      {choices.length > 0 && (
        <div className="flex flex-wrap gap-2">
          {choices.map((choice) => (
            <Button
              key={choice}
              type="button"
              variant="outline"
              className={
                choice === "delete"
                  ? "text-red-700 dark:text-red-300"
                  : undefined
              }
              onClick={() => {
                setMessage("");
                setAction(choice);
              }}
            >
              {ACTION_LABELS[choice]}
            </Button>
          ))}
        </div>
      )}
      {u.is_bot && (
        <p className="text-muted">
          {u.is_ghost
            ? "The Ghost User keeps the issues, merge requests, comments and other contributions of deleted users. It can’t sign in, be edited or be deleted."
            : "Bot accounts are managed by the feature that created them (deploy keys, project and deploy tokens, AI assist). They can’t be edited, made administrators or deleted here."}
        </p>
      )}
      {message && <p role="status">{message}</p>}
      {action && choices.includes(action) && (
        <Confirm
          key={action}
          user={u}
          action={action}
          blockers={u.deletion_blockers}
          onCancel={() => {
            setAction(undefined);
          }}
          onDone={async (done) => {
            setAction(undefined);
            if (action === "delete") {
              router.push("/-/admin/users");
              return;
            }
            setMessage(done);
            await user.refetch();
          }}
        />
      )}
      <section aria-labelledby="account-heading" className="grid gap-3">
        <h2 id="account-heading" className="text-lg font-semibold">
          Account
        </h2>
        <Panel>
          <dl className="divide-y divide-line">
            <Row label="Name">{u.name}</Row>
            <Row label="Username">@{u.username}</Row>
            <Row label="Email">{u.email}</Row>
            <Row label="State">{stateLabel(u.state)}</Row>
            <Row label="Access level">
              {u.is_admin ? "Administrator" : "Regular"}
            </Row>
            <Row label="Two-factor authentication">{twoFactor(u)}</Row>
            <Row label="SSH keys">{format.number(u.ssh_keys)}</Row>
            <Row label="GPG keys">{format.number(u.gpg_keys)}</Row>
            <Row label="Personal access tokens">
              {format.number(u.personal_access_tokens)} active
            </Row>
            <Row label="Member since">
              <TimeAgo value={u.created_at} />
            </Row>
            <Row label="Last sign-in">
              {u.last_sign_in_at ? (
                <TimeAgo value={u.last_sign_in_at} />
              ) : (
                "Never"
              )}
            </Row>
            <Row label="Last activity">
              {u.last_activity_at ? (
                <TimeAgo value={u.last_activity_at} />
              ) : (
                "None recorded"
              )}
            </Row>
            {u.invitation_expires_at && (
              <Row label="Invitation expires">
                <TimeAgo value={u.invitation_expires_at} />
              </Row>
            )}
          </dl>
        </Panel>
      </section>
      <section aria-labelledby="memberships-heading" className="grid gap-3">
        <h2 id="memberships-heading" className="text-lg font-semibold">
          Groups and projects
        </h2>
        {u.memberships.length ? (
          <Panel className="p-0 sm:p-0">
            <ul aria-label="Memberships" className="divide-y divide-line">
              {u.memberships.map((m) => (
                <li
                  key={m.source_type + String(m.source_id)}
                  className="flex flex-wrap items-center justify-between gap-2 p-4"
                >
                  <span className="min-w-0 wrap-anywhere">
                    <Link
                      href={"/" + m.full_path}
                      className="font-medium hover:underline"
                    >
                      {m.name}
                    </Link>{" "}
                    <span className="text-sm text-muted">
                      {m.source_type === "group" ? "Group" : "Project"} ·{" "}
                      {m.full_path}
                    </span>
                  </span>
                  <span className="text-sm">
                    {ROLES[m.access_level] ?? String(m.access_level)}
                    {m.expires_at && (
                      <span className="text-muted">
                        {" "}
                        · expires <TimeAgo value={m.expires_at} />
                      </span>
                    )}
                  </span>
                </li>
              ))}
            </ul>
          </Panel>
        ) : (
          <p className="text-muted">Not a member of any group or project.</p>
        )}
        {u.memberships_truncated && (
          <p className="text-sm text-muted">Showing the first 100.</p>
        )}
      </section>
    </div>
  );
}

const editSchema = z.object({
  name: z.string().trim().min(1, "Enter a name.").max(128),
  username: z
    .string()
    .regex(
      /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,62}$/,
      "Use letters, numbers, hyphens or underscores. Start with a letter or number.",
    ),
  email: z.email("Enter an email address.").max(254),
  access_level: z.enum(["regular", "admin"]),
});

/**
 * Why the access level can't be changed, if it can't: an administrator can't remove
 * their own administrator access, the last active administrator stays one, and bots are
 * never administrators.
 */
export function accessLevelLock(
  user: Pick<Detail, "id" | "is_admin" | "is_bot" | "state">,
  viewerId: number | undefined,
  activeAdmins: number | undefined,
) {
  if (user.is_bot)
    return "Bot accounts can’t be made administrators or edited.";
  if (user.is_admin && user.id === viewerId)
    return "You can’t remove your own administrator access. Ask another administrator.";
  if (
    user.is_admin &&
    user.state === "active" &&
    activeAdmins !== undefined &&
    activeAdmins <= 1
  )
    return "This is the last active administrator. Make another user an administrator first.";
  return undefined;
}

/** `/-/admin/users/<username>/edit`: name, username, email and access level. */
export function UserEdit({ username }: { username: string }) {
  const user = useAdminUser(username);
  const { data: me } = useAccount();
  const router = useRouter();
  const admins = useQuery({
    queryKey: ["admin", "users", "active-admins"],
    queryFn: async () =>
      (
        await read(
          api.GET("/api/v1/admin/users", {
            params: { query: { admins: true, state: "active", per_page: 2 } },
          }),
        )
      ).length,
  });
  if (user.error)
    return <Retry heading="User" error={user.error} refetch={user.refetch} />;
  if (user.isPending) return <Loading variant="page" />;
  const u = user.data;
  if (!u) return <NotFound what="user" />;
  const lock = accessLevelLock(u, me?.id, admins.data);
  if (u.is_bot)
    return (
      <Panel className="max-w-xl">
        <p>{lock}</p>
      </Panel>
    );
  return (
    <Panel className="max-w-2xl">
      <Form
        submit="Save changes"
        onSave={async (fields) => {
          const input = editSchema.parse({
            ...fields,
            // A disabled fieldset submits no access level: keep the current one.
            access_level: Object.hasOwn(fields, "access_level")
              ? fields.access_level
              : u.is_admin
                ? "admin"
                : "regular",
          });
          const body: Models["AdminUpdateUser"] = {};
          if (input.name !== u.name) body.name = input.name;
          if (input.username !== u.username) body.username = input.username;
          if (input.email.toLowerCase() !== u.email.toLowerCase())
            body.email = input.email;
          const admin = input.access_level === "admin";
          if (!lock && admin !== u.is_admin) body.is_admin = admin;
          if (Object.keys(body).length) {
            const saved = await read(
              api.PATCH("/api/v1/admin/users/{id}", {
                params: { path: { id: u.id } },
                body,
              }),
            );
            await user.refetch();
            router.push(userPath(saved.username));
            return;
          }
          router.push(userPath(u.username));
        }}
      >
        <Field label="Name">
          <Input
            name="name"
            required
            maxLength={128}
            autoComplete="off"
            defaultValue={u.name}
          />
        </Field>
        <Field
          label="Username"
          hint="The personal namespace follows the username. Links to the old username stop working. Someone with personal projects keeps their username."
        >
          <Input
            name="username"
            required
            maxLength={63}
            autoComplete="off"
            defaultValue={u.username}
          />
        </Field>
        <Field
          label="Email"
          hint="An address set by an administrator counts as confirmed. The user is signed out everywhere and both addresses are notified."
        >
          <Input
            name="email"
            type="email"
            required
            maxLength={254}
            autoComplete="off"
            defaultValue={u.email}
          />
        </Field>
        <fieldset
          className="grid gap-3"
          disabled={Boolean(lock)}
          aria-describedby={lock ? "access-level-lock" : undefined}
        >
          <legend className="mb-1 font-medium">Access level</legend>
          {(
            [
              [
                "regular",
                "Regular",
                "Regular users have access to their groups and projects.",
              ],
              [
                "admin",
                "Administrator",
                "Administrators have access to all groups, projects and users and can manage all features in this installation.",
              ],
            ] as const
          ).map(([value, label, description]) => (
            <label key={value} className="flex items-start gap-3">
              <input
                type="radio"
                name="access_level"
                value={value}
                defaultChecked={(value === "admin") === u.is_admin}
                className="mt-1 size-4"
              />
              <span className="grid gap-0.5">
                <span className="font-medium">{label}</span>
                <span className="text-sm text-muted">{description}</span>
              </span>
            </label>
          ))}
          {lock && (
            <p id="access-level-lock" className="text-sm text-muted">
              {lock}
            </p>
          )}
        </fieldset>
      </Form>
      <Button asChild variant="ghost" className="mt-3">
        <Link href={userPath(u.username)}>Cancel</Link>
      </Button>
    </Panel>
  );
}
