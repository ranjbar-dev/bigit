"use client";
import type { ReactNode } from "react";
import Link from "next/link";
import { useQuery } from "@tanstack/react-query";
import {
  BookOpen,
  FileText,
  GitBranch,
  GitCommitHorizontal,
  HardDrive,
  LockKeyhole,
  Plus,
  Rocket,
  ShieldHalf,
  Tag,
  Webhook,
} from "lucide-react";
import { Loading } from "@/components/ui/spinner";
import { formatBytes } from "@/features/ci/model";
import { canEditRepository } from "@/features/editor/pages";
import { Retry } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { api, read, type Models } from "@/lib/api/client";
import { Languages } from "./browser";
import { link, type Project } from "./model";

type Summary = Models["RepositorySummary"];

/** The project's initial, name and visibility above its repository. */
export function ProjectHeading({ project }: { project: Project }) {
  const internal = project.visibility === "internal";
  const Icon = internal ? ShieldHalf : LockKeyhole;
  const label = internal
    ? "Internal: every signed-in user can see this project"
    : "Private: only members can see this project";
  return (
    <div className="grid gap-2">
      <div className="flex min-w-0 items-center gap-3">
        <span
          aria-hidden="true"
          className="grid size-12 shrink-0 place-items-center rounded-lg border border-indigo-500/30 bg-indigo-500/10 text-2xl text-accent"
        >
          {Array.from(project.name)[0]?.toUpperCase()}
        </span>
        <h1 className="text-2xl font-semibold tracking-tight wrap-anywhere sm:text-3xl">
          {project.name}
        </h1>
        <span role="img" aria-label={label} title={label}>
          <Icon aria-hidden="true" size={16} className="text-muted" />
        </span>
      </div>
      {project.description && (
        <p className="text-muted wrap-anywhere">{project.description}</p>
      )}
      {project.archived && (
        <p className="text-muted">Archived · This project is read-only.</p>
      )}
    </div>
  );
}

function Item({
  href,
  icon,
  children,
  add = false,
}: {
  href: string;
  icon: ReactNode;
  children: ReactNode;
  add?: boolean;
}) {
  return (
    <li>
      <Link
        href={href}
        className={
          "flex min-h-8 items-center gap-2.5 hover:underline [&_svg]:size-4 [&_svg]:shrink-0 " +
          (add ? "text-accent" : "[&_svg]:text-muted")
        }
      >
        {icon}
        <span className="min-w-0 wrap-anywhere">{children}</span>
      </Link>
    </li>
  );
}

function count(value: number, one: string, many: string) {
  return (
    <>
      <strong className="font-semibold">{value.toLocaleString()}</strong>{" "}
      {value === 1 ? one : many}
    </>
  );
}

/** GitLab's "Project information" column: languages, counts, key files, creation date. */
export function ProjectInformation({ project }: { project: Project }) {
  const summary = useQuery({
    queryKey: ["summary", project.id],
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/repository/summary", {
          params: { path: { id: String(project.id) } },
        }),
      ),
  });
  return (
    <aside
      aria-labelledby="project-information"
      className="grid min-w-0 content-start gap-4 text-sm"
    >
      <h2 id="project-information" className="text-base font-semibold">
        Project information
      </h2>
      <Languages project={project} />
      {summary.isPending ? (
        <Loading />
      ) : summary.isError ? (
        <Retry error={summary.error} refetch={summary.refetch} />
      ) : (
        <Details project={project} summary={summary.data} />
      )}
    </aside>
  );
}

function Details({ project, summary }: { project: Project; summary: Summary }) {
  const format = useFormat();
  const branch = project.default_branch;
  const edit = canEditRepository(project);
  const files = [
    { path: summary.readme, label: "README", name: "README.md" },
    { path: summary.license, label: "LICENSE", name: "LICENSE" },
    { path: summary.changelog, label: "CHANGELOG", name: "CHANGELOG.md" },
    {
      path: summary.contributing,
      label: "CONTRIBUTING",
      name: "CONTRIBUTING.md",
    },
  ];
  // A new file needs a branch to be added to.
  const missing = edit && summary.commit_count > 0;
  const present = files.filter((file) => file.path);
  return (
    <>
      <ul
        aria-label="Repository statistics"
        className="border-t border-line pt-3"
      >
        <Item
          href={link(project, "commits", branch)}
          icon={<GitCommitHorizontal aria-hidden="true" />}
        >
          {count(summary.commit_count, "Commit", "Commits")}
        </Item>
        <Item
          href={link(project, "branches")}
          icon={<GitBranch aria-hidden="true" />}
        >
          {count(summary.branch_count, "Branch", "Branches")}
        </Item>
        <Item href={link(project, "tags")} icon={<Tag aria-hidden="true" />}>
          {count(summary.tag_count, "Tag", "Tags")}
        </Item>
        <li className="flex min-h-8 items-center gap-2.5">
          <HardDrive aria-hidden="true" size={16} className="text-muted" />
          <span>
            <strong className="font-semibold">
              {formatBytes(summary.repository_size)}
            </strong>{" "}
            Repository size
          </span>
        </li>
      </ul>
      <ul aria-label="Project files" className="border-t border-line pt-3">
        {present.map(({ path, label }) => (
          <Item
            key={label}
            href={link(project, "blob", branch, path ?? undefined)}
            icon={<FileText aria-hidden="true" />}
          >
            {label}
          </Item>
        ))}
        {summary.ci_config && (
          <Item
            href={link(project, "blob", branch, summary.ci_config)}
            icon={<Rocket aria-hidden="true" />}
          >
            CI/CD configuration
          </Item>
        )}
        {project.wiki_enabled && (
          <Item
            href={"/" + project.full_path + "/-/wikis"}
            icon={<BookOpen aria-hidden="true" />}
          >
            Wiki
          </Item>
        )}
        {missing &&
          files
            .filter((file) => !file.path)
            .map(({ label, name }) => (
              <Item
                key={label}
                add
                href={link(project, "new", branch) + "?file_name=" + name}
                icon={<Plus aria-hidden="true" />}
              >
                Add {label}
              </Item>
            ))}
        {missing && !summary.ci_config && (
          <Item
            add
            href={"/" + project.full_path + "/-/ci/editor"}
            icon={<Plus aria-hidden="true" />}
          >
            Set up CI/CD
          </Item>
        )}
        {project.access_level >= 40 && !project.archived && (
          <Item
            add
            href={"/" + project.full_path + "/-/hooks"}
            icon={<Webhook aria-hidden="true" />}
          >
            Configure webhooks
          </Item>
        )}
      </ul>
      <dl className="grid gap-3 border-t border-line pt-4">
        <div>
          <dt className="font-semibold">Created on</dt>
          <dd className="mt-0.5">
            <time dateTime={summary.created_at}>
              {format.date(summary.created_at.slice(0, 10))}
            </time>
          </dd>
        </div>
        <div>
          <dt className="font-semibold">Project ID</dt>
          <dd className="mt-0.5 font-mono">{project.id}</dd>
        </div>
      </dl>
    </>
  );
}
