"use client";
import Link from "next/link";
import {
  BookOpen,
  GitBranch,
  GitCompare,
  History as Clock,
  ShieldCheck,
  Tag,
} from "lucide-react";
import { Clone, Picker, Tree } from "./browser";
import { link, type Project } from "./model";
import { FileView } from "./file";
import { History, Blame, CommitView, Compare } from "./history";
import { Protection, Refs } from "./refs";
import { AddMenu } from "@/features/editor/actions";
import { LfsSettings } from "@/features/mirrors/lfs";

export function Repository({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  if (project.access_level < 20 && project.visibility !== "internal")
    return <p>Repository access requires the Reporter role.</p>;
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
    ...(project.access_level >= 40
      ? [
          {
            label: "Protected refs",
            href: link(project, "settings", "repository"),
            icon: ShieldCheck,
            active: view === "settings",
          },
        ]
      : []),
  ];
  return (
    <div className="grid min-w-0 gap-5">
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
      {view === "tree" && <Tree browse={browse} home={!route.length} />}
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
      {view === "settings" && <Protection project={project} />}
      {view === "settings" && project.access_level >= 40 && (
        <LfsSettings project={project} />
      )}
    </div>
  );
}
