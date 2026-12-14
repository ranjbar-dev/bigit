"use client";
import { NotFound } from "@/features/issues/components";
import { useContext, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { api, complete, read, type Models } from "@/lib/api/client";
import { AddCredential, CredentialRow } from "@/features/auth/credentials";
import { CurrentPassword, sudo, useElevated } from "@/features/auth/sudo";
import {
  Form,
  Panel,
  ReadOnlySession,
  Retry,
  Skeleton,
} from "@/features/shared/form";
import { LoadMore, usePages } from "@/features/shared/pages";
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
  if (entries.isPending) return <Skeleton />;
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

export function ProjectTokens({ project }: { project: Project }) {
  const readOnly = useContext(ReadOnlySession);
  const [unlocked, setUnlocked] = useState<number>();
  // A session that is already re-authenticated does not need to confirm again.
  const active = useElevated();
  useEffect(() => {
    if (active) setUnlocked((current) => current ?? Date.now());
  }, [active]);
  const [kind, setKind] = useState<Kind>("project");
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
  if (project.access_level !== 50 || readOnly) return <NotFound what="page" />;
  return (
    <>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-lg font-semibold">Access tokens</h2>
        {unlocked && (
          <Button
            variant="outline"
            onClick={() => {
              setUnlocked(undefined);
            }}
          >
            Lock token settings
          </Button>
        )}
      </div>
      <p className="text-muted">
        These tokens only grant access to this project. They stay active if
        their creator leaves the project.
      </p>
      {unlocked ? (
        <>
          <div className="flex flex-wrap gap-2">
            {(["project", "deploy"] as const).map((value) => (
              <Button
                variant={value === kind ? "default" : "outline"}
                aria-pressed={value === kind}
                key={value}
                onClick={() => {
                  setKind(value);
                }}
              >
                {types[value].title}
              </Button>
            ))}
          </div>
          <TokenList
            key={kind}
            project={project}
            kind={kind}
            unlocked={unlocked}
          />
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
              Confirm your identity to view project access tokens and deploy
              tokens for up to 10 minutes.
            </p>
            <CurrentPassword />
          </Form>
        </Panel>
      )}
    </>
  );
}
