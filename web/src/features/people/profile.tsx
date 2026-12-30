"use client";
import type { ReactNode } from "react";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import { CalendarDays, FileCode, Pencil } from "lucide-react";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { Button } from "@/components/ui/button";
import { Loading } from "@/components/ui/spinner";
import { useAccount } from "@/features/auth/account";
import { NotFound, TimeAgo } from "@/features/issues/components";
import { Panel, Retry } from "@/features/shared/form";
import { UserAvatar } from "@/features/shared/avatar";
import { useFormat } from "@/features/shared/format";
import { LoadMore, usePages } from "@/features/shared/pages";
import { usePageTitle } from "@/features/shared/title";
import { ResourceList } from "@/features/namespaces/list";
import { useLiveProjects } from "@/features/namespaces/live";
import { ActivityList } from "./activity";
import { ContributionCalendar } from "./calendar";
import { peopleKeys, profileHref, TABS, type Tab } from "./model";

type Profile = Models["UserProfile"];
/** Activity shown below the calendar; "View all" opens the rest. */
const RECENT = 10;

function Nothing({ children }: { children: ReactNode }) {
  return (
    <Panel className="py-12 text-center text-muted">
      <p>{children}</p>
    </Panel>
  );
}

function Activity({
  user,
  recent = false,
}: {
  user: Profile;
  recent?: boolean;
}) {
  const count = recent ? RECENT : 20;
  const list = usePages<Models["ActivityEvent"]>(
    peopleKeys.events(user.username, count),
    ({ cursor }) =>
      api.GET("/api/v1/users/{username}/events", {
        params: {
          path: { username: user.username },
          query: { cursor, per_page: count },
        },
      }),
  );
  if (list.isPending) return <Loading />;
  if (list.isError) return <Retry error={list.error} refetch={list.refetch} />;
  if (!list.items.length)
    return (
      <Nothing>No activity yet, or none in projects that you can see.</Nothing>
    );
  return (
    <div className="grid min-w-0 gap-6">
      <ActivityList events={list.items} />
      {!recent && <LoadMore list={list} />}
    </div>
  );
}

function Overview({ user }: { user: Profile }) {
  const format = useFormat();
  const calendar = useQuery({
    queryKey: peopleKeys.calendar(user.username),
    queryFn: () =>
      read(
        api.GET("/api/v1/users/{username}/calendar", {
          params: { path: { username: user.username } },
        }),
      ),
  });
  return (
    <div className="grid min-w-0 gap-6">
      <section aria-labelledby="calendar" className="grid min-w-0 gap-4">
        <div className="flex items-center justify-between gap-4">
          <h2 id="calendar" className="text-lg font-semibold">
            Activity
          </h2>
          <Link
            href={profileHref(user.username, "activity")}
            className="text-sm text-accent hover:underline"
          >
            View all
          </Link>
        </div>
        {calendar.isPending ? (
          <Loading />
        ) : calendar.isError ? (
          <Retry error={calendar.error} refetch={calendar.refetch} />
        ) : (
          <>
            <ContributionCalendar calendar={calendar.data} />
            <h3 className="font-semibold">
              {format.number(calendar.data.total)}{" "}
              {calendar.data.total === 1 ? "contribution" : "contributions"} in
              the last 12 months
            </h3>
          </>
        )}
      </section>
      <Activity user={user} recent />
    </div>
  );
}

function Projects({
  user,
  tab,
}: {
  user: Profile;
  tab: "projects" | "contributed";
}) {
  const list = usePages<Models["Project"]>(
    peopleKeys.list(user.username, tab),
    (query) =>
      api.GET("/api/v1/users/{username}/projects", {
        params: {
          path: { username: user.username },
          query: { ...query, contributed: tab === "contributed" },
        },
      }),
  );
  useLiveProjects(list);
  if (list.isPending) return <Loading />;
  if (list.isError) return <Retry error={list.error} refetch={list.refetch} />;
  if (!list.items.length)
    return (
      <Nothing>
        {tab === "projects"
          ? "No personal projects that you can see."
          : "No contributions in the last 12 months to projects that you can see."}
      </Nothing>
    );
  return (
    <>
      <ResourceList items={list.items} />
      <LoadMore list={list} />
    </>
  );
}

function Groups({ user }: { user: Profile }) {
  const list = usePages<Models["Group"]>(
    peopleKeys.list(user.username, "groups"),
    (query) =>
      api.GET("/api/v1/users/{username}/groups", {
        params: { path: { username: user.username }, query },
      }),
  );
  if (list.isPending) return <Loading />;
  if (list.isError) return <Retry error={list.error} refetch={list.refetch} />;
  if (!list.items.length) return <Nothing>No groups that you can see.</Nothing>;
  return (
    <>
      <ResourceList items={list.items} />
      <LoadMore list={list} />
    </>
  );
}

function Snippets({ user }: { user: Profile }) {
  const list = usePages<Models["Snippet"]>(
    peopleKeys.list(user.username, "snippets"),
    (query) =>
      api.GET("/api/v1/snippets/all", {
        params: { query: { ...query, author_id: user.id } },
      }),
  );
  if (list.isPending) return <Loading />;
  if (list.isError) return <Retry error={list.error} refetch={list.refetch} />;
  if (!list.items.length)
    return <Nothing>No snippets that you can see.</Nothing>;
  return (
    <>
      <Panel className="p-0 sm:p-0">
        <ul aria-label="Snippets" className="divide-y divide-line">
          {list.items.map((snippet) => (
            <li key={snippet.id} className="flex items-center gap-3 p-4">
              <FileCode aria-hidden size={18} className="text-muted" />
              <Link
                href={"/-/snippets/" + String(snippet.id)}
                className="min-w-0 flex-1 font-semibold wrap-anywhere hover:underline"
              >
                {snippet.title}
              </Link>
              <span className="text-xs text-muted">
                <TimeAgo value={snippet.updated_at} />
              </span>
            </li>
          ))}
        </ul>
      </Panel>
      <LoadMore list={list} />
    </>
  );
}

/** `/<username>` and `/users/<username>/<tab>`: GitLab's user profile. */
export function UserProfile({
  username,
  tab,
}: {
  username: string;
  tab?: Tab;
}) {
  const account = useAccount();
  const format = useFormat();
  const profile = useQuery({
    queryKey: peopleKeys.profile(username),
    queryFn: () =>
      read(
        api.GET("/api/v1/users/{username}", { params: { path: { username } } }),
      ),
  });
  const label = TABS.find((item) => item.key === tab)?.label;
  usePageTitle(label ?? "", profile.data?.name ?? username);
  if (profile.isPending) return <Loading variant="page" />;
  if (profile.isError)
    return profile.error instanceof ApiFailure &&
      profile.error.status === 404 ? (
      <NotFound what="user, project or group" />
    ) : (
      <Retry
        heading="User profile"
        error={profile.error}
        refetch={profile.refetch}
      />
    );
  const user = profile.data;
  const blocked = user.state === "blocked";
  return (
    <div className="grid min-w-0 gap-8">
      <header className="flex flex-wrap items-center gap-5">
        <UserAvatar user={user} size={96} />
        <div className="mr-auto grid min-w-0 gap-1">
          <h1 className="text-3xl font-semibold tracking-tight wrap-anywhere">
            {user.name}
          </h1>
          <p className="text-lg text-muted wrap-anywhere">@{user.username}</p>
          <p className="flex items-center gap-1.5 text-sm text-muted">
            <CalendarDays aria-hidden size={15} />
            Member since {format.date(user.created_at.slice(0, 10))}
          </p>
        </div>
        {account.data?.id === user.id && (
          <Button asChild variant="outline">
            <Link href="/-/profile">
              <Pencil />
              Edit profile
            </Link>
          </Button>
        )}
      </header>
      {blocked && (
        <p role="note" className="rounded-lg border border-line p-3">
          This user is blocked.
        </p>
      )}
      {!tab ? (
        <Overview user={user} />
      ) : (
        <section aria-labelledby="tab" className="grid min-w-0 gap-4">
          <h2 id="tab" className="text-lg font-semibold">
            {label}
          </h2>
          {tab === "activity" ? (
            <Activity user={user} />
          ) : tab === "groups" ? (
            <Groups user={user} />
          ) : tab === "snippets" ? (
            <Snippets user={user} />
          ) : (
            <Projects key={tab} user={user} tab={tab} />
          )}
        </section>
      )}
    </div>
  );
}
