"use client";
import Link from "next/link";
import {
  BookOpen,
  GitBranch,
  GitCompare,
  History as Clock,
  Tag,
} from "lucide-react";
import { Clone, Picker, Tree } from "./browser";
import { link, type Project } from "./model";
import { FileView } from "./file";
import { History, Blame, CommitView, Compare } from "./history";
import { Refs } from "./refs";
import { titlePath, usePageTitle } from "@/features/shared/title";
import { AddMenu } from "@/features/editor/actions";
import { ProjectHeading, ProjectInformation } from "./information";

function Title({ parts }: { parts: string[] }) {
  usePageTitle(...parts);
  return null;
}

/** The tab title of a repository view; a commit sets its own once loaded. */
function viewTitle(
  view: string,
  revision: string,
  path: string,
  home: boolean,
  where: string,
) {
  switch (view) {
    case "tree":
      return home ? [where] : [path || "Files", revision, where];
    case "blob":
    case "raw":
      return [path, revision, where];
    case "blame":
      return [path, "Blame", revision, where];
    case "commits":
      return ["Commits", revision, where];
    case "branches":
      return ["Branches", where];
    case "tags":
      return ["Tags", where];
    case "compare":
      return ["Compare revisions", where];
    default:
      return [where];
  }
}

export function Repository({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  if (project.access_level < 20 && project.visibility !== "internal")
    return (
      <div className="grid min-w-0 gap-5">
        {!route.length && <ProjectHeading project={project} />}
        <p>Repository access requires the Reporter role.</p>
      </div>
    );
  const [view = "tree", argument, ...parts] = route;
  const revision =
    ["tree", "blob", "raw", "blame", "commits"].includes(view) && argument
      ? argument
      : project.default_branch;
  const path = parts.join("/");
  const browse = { project, revision, path };
  const nav = [
    {
      label: "Files",
      href: link(project, "tree", revision),
      icon: BookOpen,
      active: ["tree", "blob", "blame", "raw"].includes(view),
    },
    {
      label: "Commits",
      href: link(project, "commits", revision),
      icon: Clock,
      active: view === "commit" || view === "commits",
    },
    {
      label: "Branches",
      href: link(project, "branches"),
      icon: GitBranch,
      active: view === "branches",
    },
    {
      label: "Tags",
      href: link(project, "tags"),
      icon: Tag,
      active: view === "tags",
    },
    {
      label: "Compare revisions",
      href: link(project, "compare"),
      icon: GitCompare,
      active: view === "compare",
    },
  ];
  const home = !route.length;
  const content = (
    <div className="grid min-w-0 content-start gap-5">
      {view !== "commit" && (
        <Title
          parts={viewTitle(
            view,
            revision,
            path,
            home,
            titlePath(project.full_path),
          )}
        />
      )}
      {/* The project's home page links to these from "Project information". */}
      {!home && (
        <nav
          aria-label="Repository"
          className="flex gap-4 overflow-x-auto border-b border-line"
        >
          {nav.map(({ label, href, icon: Icon, active }) => (
            <Link
              className={
                "flex shrink-0 items-center gap-2 border-b-2 py-3 font-medium " +
                (active
                  ? "border-accent text-accent"
                  : "border-transparent text-muted hover:text-accent")
              }
              key={href}
              href={href}
              aria-current={active ? "page" : undefined}
            >
              <Icon size={16} />
              {label}
            </Link>
          ))}
        </nav>
      )}
      {["tree", "blob", "blame", "raw", "commits"].includes(view) && (
        <div className="flex min-w-0 flex-wrap items-center gap-3">
          <Picker browse={browse} />
          <nav
            aria-label="File path"
            className="mr-auto flex min-w-0 flex-wrap gap-2"
          >
            <Link
              className="font-semibold text-accent wrap-anywhere"
              href={link(project, "tree", revision)}
            >
              {project.full_path.split("/").at(-1)}
            </Link>
            {parts.map((part, i) => (
              <span key={i} className="flex min-w-0 gap-2 wrap-anywhere">
                /
                <Link
                  className="hover:underline"
                  href={link(
                    project,
                    i === parts.length - 1 &&
                      ["blob", "raw", "blame"].includes(view)
                      ? "blob"
                      : "tree",
                    revision,
                    parts.slice(0, i + 1).join("/"),
                  )}
                >
                  {part}
                </Link>
              </span>
            ))}
          </nav>
          <Picker browse={browse} files />
          {view === "tree" && <AddMenu browse={browse} />}
          <Clone browse={browse} />
        </div>
      )}
      {view === "tree" && <Tree browse={browse} home={home} />}
      {(view === "blob" || view === "raw") && (
        <FileView browse={browse} raw={view === "raw"} />
      )}
      {view === "blame" && <Blame browse={browse} />}
      {view === "commits" && <History browse={browse} />}
      {view === "commit" && <CommitView project={project} sha={argument} />}
      {view === "compare" && <Compare project={project} pair={argument} />}
      {(view === "branches" || view === "tags") && (
        <Refs project={project} tags={view === "tags"} />
      )}
    </div>
  );
  return home ? (
    <div className="grid min-w-0 gap-5">
      <ProjectHeading project={project} />
      <div className="grid min-w-0 gap-8 lg:grid-cols-[minmax(0,1fr)_17rem]">
        {content}
        <ProjectInformation project={project} />
      </div>
    </div>
  ) : (
    content
  );
}
