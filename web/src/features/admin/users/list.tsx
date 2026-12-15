"use client";
import { Loading } from "@/components/ui/spinner";
import Link from "next/link";
import { useState, type ReactNode } from "react";
import { api, type Models } from "@/lib/api/client";
import type { operations } from "@/lib/api/schema";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Panel, Retry } from "@/features/shared/form";
import { usePages, LoadMore } from "@/features/shared/pages";
import { UserAvatar } from "@/features/profile/avatar";
import { TimeAgo } from "@/features/issues/components";
import { useAccount } from "@/features/auth/account";
import { cn } from "@/lib/utils";
import {
  ACTION_LABELS,
  actionsFor,
  Confirm,
  type Action,
  type Viewer,
} from "./actions";

type AdminUser = Models["AdminUser"];
type Query = NonNullable<operations["admin_users"]["parameters"]["query"]>;

/** The list tabs (GitLab: Active, Admins, 2FA enabled, …). */
export const FILTERS: { key: string; label: string; query: Query }[] = [
  { key: "all", label: "All", query: {} },
  { key: "active", label: "Active", query: { state: "active" } },
  { key: "admins", label: "Admins", query: { admins: true } },
  {
    key: "two_factor_enabled",
    label: "2FA enabled",
    query: { two_factor: "enabled" },
  },
  {
    key: "two_factor_disabled",
    label: "2FA disabled",
    query: { two_factor: "disabled" },
  },
  { key: "blocked", label: "Blocked", query: { state: "blocked" } },
  { key: "pending", label: "Pending", query: { state: "pending" } },
  { key: "bots", label: "Bots", query: { bots: true } },
];

export function userPath(username: string) {
  return "/-/admin/users/" + encodeURIComponent(username);
}

export function Badge({
  children,
  tone = "neutral",
}: {
  children: ReactNode;
  tone?: "neutral" | "info" | "danger" | "warning";
}) {
  return (
    <span
      className={cn(
        "inline-flex min-h-6 items-center rounded-full border px-2 text-xs font-semibold",
        tone === "info" &&
          "border-indigo-500/40 bg-indigo-500/10 text-indigo-800 dark:text-indigo-200",
        tone === "danger" &&
          "border-red-500/40 bg-red-500/10 text-red-800 dark:text-red-200",
        tone === "warning" &&
          "border-amber-500/50 bg-amber-500/10 text-amber-900 dark:text-amber-200",
        tone === "neutral" && "border-line text-muted",
      )}
    >
      {children}
    </span>
  );
}

/** Administrator, Blocked, Pending, Bot and "It's you" badges. */
export function UserBadges({
  user,
  self,
}: {
  user: Pick<AdminUser, "is_admin" | "state" | "is_bot">;
  self: boolean;
}) {
  return (
    <>
      {user.is_admin && <Badge tone="info">Administrator</Badge>}
      {user.state === "blocked" && <Badge tone="danger">Blocked</Badge>}
      {user.state === "pending" && <Badge tone="warning">Pending</Badge>}
      {user.is_bot && <Badge>Bot</Badge>}
      {self && <Badge>It’s you</Badge>}
    </>
  );
}

/** Admin area → Users: search, filter tabs, sort, rows with actions, keyset pages. */
export function UsersList() {
  const { data: me } = useAccount();
  const viewer: Viewer = {
    id: me?.id ?? 0,
    impersonating: Boolean(me?.impersonator_id),
  };
  const [filter, setFilter] = useState("all");
  const [search, setSearch] = useState("");
  const [sort, setSort] = useState<"desc" | "asc">("desc");
  const [confirm, setConfirm] = useState<{ id: number; action: Action }>();
  const [message, setMessage] = useState("");
  const tab = FILTERS.find((f) => f.key === filter) ?? FILTERS[0];
  const users = usePages<AdminUser>(
    ["admin", "users", filter, search, sort],
    (page) =>
      api.GET("/api/v1/admin/users", {
        params: {
          query: {
            ...page,
            ...tab.query,
            ...(search ? { search } : {}),
            sort,
          },
        },
      }),
  );
  return (
    <div className="grid min-w-0 gap-4">
      <div
        role="group"
        aria-label="Filter users"
        className="flex flex-wrap gap-2"
      >
        {FILTERS.map((f) => (
          <Button
            key={f.key}
            type="button"
            variant={f.key === filter ? "default" : "outline"}
            aria-pressed={f.key === filter}
            onClick={() => {
              setFilter(f.key);
              setConfirm(undefined);
            }}
          >
            {f.label}
          </Button>
        ))}
      </div>
      <div className="flex flex-wrap items-end gap-3">
        <form
          role="search"
          aria-label="Users"
          className="flex min-w-0 flex-1 flex-wrap items-end gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            const value = new FormData(e.currentTarget).get("search");
            setSearch(typeof value === "string" ? value.trim() : "");
            setConfirm(undefined);
          }}
        >
          <label className="grid min-w-0 flex-1 gap-1.5">
            <span className="font-medium">Search users</span>
            <Input
              name="search"
              type="search"
              maxLength={64}
              placeholder="Username, name or email"
              defaultValue={search}
            />
          </label>
          <Button type="submit" variant="outline">
            Search
          </Button>
        </form>
        <label className="grid gap-1.5">
          <span className="font-medium">Sort by</span>
          <Select
            value={sort}
            onChange={(e) => {
              setSort(e.target.value === "asc" ? "asc" : "desc");
            }}
          >
            <option value="desc">Last created</option>
            <option value="asc">Oldest created</option>
          </Select>
        </label>
      </div>
      {message && <p role="status">{message}</p>}
      {users.error ? (
        <Retry error={users.error} refetch={users.refetch} />
      ) : users.isPending ? (
        <Loading variant="panel" />
      ) : !users.items.length ? (
        <Panel>
          <p>{search ? "No users match your search." : "No users found."}</p>
        </Panel>
      ) : (
        <Panel className="p-0 sm:p-0">
          <ul aria-label="Users" className="divide-y divide-line">
            {users.items.map((user) => {
              const choices = actionsFor(user, viewer);
              const self = user.id === viewer.id;
              return (
                <li key={user.id} className="grid gap-3 p-4 sm:p-5">
                  <div className="flex flex-wrap items-start gap-3">
                    <UserAvatar user={user} size={40} />
                    <div className="grid min-w-0 flex-1 gap-1 wrap-anywhere">
                      <div className="flex flex-wrap items-center gap-2">
                        <Link
                          href={userPath(user.username)}
                          className="font-semibold hover:underline"
                        >
                          {user.name}
                        </Link>
                        <span className="text-muted">@{user.username}</span>
                        <UserBadges user={user} self={self} />
                      </div>
                      <span className="text-sm text-muted">{user.email}</span>
                      <span className="text-sm text-muted">
                        Created <TimeAgo value={user.created_at} />
                        {" · "}
                        {user.last_sign_in_at ? (
                          <TimeAgo
                            prefix="Last sign-in "
                            value={user.last_sign_in_at}
                          />
                        ) : (
                          "Never signed in"
                        )}
                        {user.two_factor_enabled ? " · 2FA enabled" : ""}
                      </span>
                    </div>
                    {!user.is_bot && (
                      <div className="flex items-center gap-2">
                        <Button asChild variant="outline">
                          <Link href={userPath(user.username) + "/edit"}>
                            Edit
                            <span className="sr-only"> @{user.username}</span>
                          </Link>
                        </Button>
                        {choices.length > 0 && (
                          <DropdownMenu modal={false}>
                            <DropdownMenuTrigger asChild>
                              <Button variant="outline" type="button">
                                <span aria-hidden>⋯</span>
                                <span className="sr-only">
                                  User actions for @{user.username}
                                </span>
                              </Button>
                            </DropdownMenuTrigger>
                            <DropdownMenuContent align="end">
                              {choices.map((action) => (
                                <DropdownMenuItem
                                  key={action}
                                  className={
                                    action === "delete"
                                      ? "text-red-700 dark:text-red-300"
                                      : undefined
                                  }
                                  onSelect={() => {
                                    setMessage("");
                                    setConfirm({ id: user.id, action });
                                  }}
                                >
                                  {ACTION_LABELS[action]}
                                </DropdownMenuItem>
                              ))}
                            </DropdownMenuContent>
                          </DropdownMenu>
                        )}
                      </div>
                    )}
                  </div>
                  {confirm?.id === user.id &&
                    choices.includes(confirm.action) && (
                      <Confirm
                        key={confirm.action}
                        user={user}
                        action={confirm.action}
                        onCancel={() => {
                          setConfirm(undefined);
                        }}
                        onDone={async (done) => {
                          setConfirm(undefined);
                          setMessage(done);
                          await users.refetch();
                        }}
                      />
                    )}
                </li>
              );
            })}
          </ul>
        </Panel>
      )}
      <LoadMore list={users} />
    </div>
  );
}
