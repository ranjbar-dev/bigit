"use client";
import { NotFound } from "@/features/issues/components";
import { useContext, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { api, complete, read, type Models } from "@/lib/api/client";
import { AddCredential, CredentialRow } from "@/features/auth/credentials";
import { CurrentPassword, sudo, useElevated } from "@/features/auth/sudo";
import { Form, Panel, ReadOnlySession, Retry } from "@/features/shared/form";
import { Loading } from "@/components/ui/spinner";
import { LoadMore, usePages } from "@/features/shared/pages";
import { SettingsPage } from "@/features/shared/settings";
import type { Project } from "./model";

const types = {
  project: {
    title: "Project access tokens",
    label: "project access token",
    list: "/api/v1/projects/{id}/access_tokens",
    remove: "/api/v1/projects/{id}/access_tokens/{token_id}",
  },
  deploy: {
    title: "Deploy tokens",
    label: "deploy token",
    list: "/api/v1/projects/{id}/deploy_tokens",
    remove: "/api/v1/projects/{id}/deploy_tokens/{token_id}",
  },
} as const;
type Kind = keyof typeof types;

function TokenList({
  project,
  kind,
  unlocked,
}: {
  project: Project;
  kind: Kind;
  unlocked: number;
}) {
  const [adding, setAdding] = useState(false);
  const { title, label, list, remove } = types[kind];
  const id = project.id;
  const entries = usePages<Models["TokenInfo"]>(
    ["project-tokens", id, kind, unlocked],
    (query) => api.GET(list, { params: { path: { id }, query } }),
  );
  if (entries.isPending) return <Loading />;
  return (
    <>
      {!project.archived && (!entries.error || adding) && (
        <div>
          <Button
            variant={adding ? "outline" : "default"}
            onClick={() => {
              setAdding(!adding);
            }}
          >
            {adding ? "Close" : "Add " + label}
          </Button>
        </div>
      )}
      {adding && !project.archived && (
        <AddCredential
          kind="tokens"
          refresh={entries.refetch}
          close={() => {
            setAdding(false);
          }}
          createScopedToken={(body) =>
            read(api.POST(list, { params: { path: { id } }, body }))
          }
        />
      )}
      {entries.error ? (
        <Retry error={entries.error} refetch={entries.refetch} />
      ) : entries.items.length ? (
        <Panel className="p-0 sm:p-0">
          <ul aria-label={title} className="divide-y divide-line">
            {entries.items.map((item) => (
              <CredentialRow
                kind="tokens"
                key={item.id}
                item={item}
                refresh={entries.refetch}
                revokeScopedToken={(token_id) =>
                  complete(
                    api.DELETE(remove, { params: { path: { id, token_id } } }),
                  )
                }
              />
            ))}
          </ul>
          <LoadMore list={entries} />
        </Panel>
      ) : (
        <Panel>No {title.toLowerCase()} yet.</Panel>
      )}
    </>
  );
}

/** Token settings unlock with sudo for 10 minutes; an elevated session is unlocked already. */
function useUnlocked() {
  const [unlocked, setUnlocked] = useState<number>();
  const active = useElevated();
  useEffect(() => {
    if (active) setUnlocked((current) => current ?? Date.now());
  }, [active]);
  useEffect(() => {
    if (!unlocked) return;
    const remaining = unlocked + 10 * 60 * 1000 - Date.now();
    const timer = setTimeout(() => {
      setUnlocked(undefined);
    }, remaining);
    return () => {
      clearTimeout(timer);
    };
  }, [unlocked]);
  return [unlocked, setUnlocked] as const;
}

/** The tokens of one kind behind the sudo step (Owner only, like the API). */
function LockedTokens({ project, kind }: { project: Project; kind: Kind }) {
  const [unlocked, setUnlocked] = useUnlocked();
  return unlocked ? (
    <>
      <div>
        <Button
          variant="outline"
          onClick={() => {
            setUnlocked(undefined);
          }}
        >
          Lock token settings
        </Button>
      </div>
      <TokenList project={project} kind={kind} unlocked={unlocked} />
    </>
  ) : (
    <Panel className="max-w-xl">
      <Form
        submit="Continue"
        onSave={async (fields) => {
          const started = Date.now();
          await sudo(fields.password);
          setUnlocked(started);
        }}
      >
        <p>
          Confirm your identity to view {types[kind].title.toLowerCase()} for up
          to 10 minutes.
        </p>
        <CurrentPassword />
      </Form>
    </Panel>
  );
}

/** Settings > Access tokens: project access tokens (Owner). */
export function ProjectTokens({ project }: { project: Project }) {
  const readOnly = useContext(ReadOnlySession);
  if (project.access_level !== 50 || readOnly) return <NotFound what="page" />;
  return (
    <SettingsPage
      path={project.full_path}
      page="Access tokens"
      title="Access token settings"
      description="Project access tokens only grant access to this project. They stay active if their creator leaves the project."
    >
      <LockedTokens project={project} kind="project" />
    </SettingsPage>
  );
}

/**
 * Settings > Repository > Deploy tokens: tokens for registries, packages and
 * Git over HTTPS (Owner in sudo mode, like the API).
 */
export function DeployTokens({ project }: { project: Project }) {
  const readOnly = useContext(ReadOnlySession);
  if (project.access_level !== 50 || readOnly) return null;
  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-4">
      <p className="max-w-3xl text-sm text-muted">
        Deploy tokens give a server or script access to this project&rsquo;s
        repository, container registry or package registry without a user
        account. They stay active if their creator leaves the project.
      </p>
      <LockedTokens project={project} kind="deploy" />
    </div>
  );
}
