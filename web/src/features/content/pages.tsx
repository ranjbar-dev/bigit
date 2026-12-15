"use client";
import { Suspense } from "react";
import dynamic from "next/dynamic";
import { Loading } from "@/components/ui/spinner";
import { NotFound } from "@/features/issues/components";
import { ProjectMarkdown } from "@/features/markdown/tools";
import type { Group, Project } from "@/features/issues/model";

const BoardsPage = dynamic(
  () => import("@/features/boards/boards").then((m) => m.BoardsPage),
  { loading: () => <Loading variant="page" /> },
);
const WikiPages = dynamic(
  () => import("@/features/wiki/wiki").then((m) => m.WikiPages),
  { loading: () => <Loading variant="page" /> },
);
const ProjectSnippets = dynamic(
  () => import("@/features/snippets/pages").then((m) => m.ProjectSnippets),
  { loading: () => <Loading variant="page" /> },
);
const Releases = dynamic(
  () => import("@/features/releases/releases").then((m) => m.ReleasePages),
  { loading: () => <Loading variant="page" /> },
);
const EditorPages = dynamic(
  () => import("@/features/editor/pages").then((m) => m.EditorPages),
  { loading: () => <Loading variant="page" /> },
);
const Mirroring = dynamic(
  () => import("@/features/mirrors/mirrors").then((m) => m.Mirroring),
  { loading: () => <Loading variant="page" /> },
);
const ImportStatusPage = dynamic(
  () => import("@/features/imports/status").then((m) => m.ImportStatusPage),
  { loading: () => <Loading variant="page" /> },
);

/** The M7 pages of a project or group (route already checked by `contentRoute`). */
export function ContentPages({
  item,
  route,
}: {
  item: Project | Group;
  route: string[];
}) {
  const [view, argument] = route;
  let page;
  if (!("visibility" in item))
    page = (
      <BoardsPage
        owner={{ kind: "group", item }}
        id={argument ? Number(argument) : undefined}
      />
    );
  else if (view === "boards")
    page = (
      <BoardsPage
        key={argument}
        owner={{ kind: "project", item }}
        id={argument ? Number(argument) : undefined}
      />
    );
  else if (
    (view === "wikis" && item.wiki_enabled === false) ||
    (view === "snippets" && item.snippets_enabled === false)
  )
    // A feature turned off reads like a missing page.
    page = <NotFound what="page" />;
  else if (view === "wikis")
    page = <WikiPages project={item} route={route.slice(1)} />;
  else if (view === "snippets")
    page = <ProjectSnippets project={item} route={route.slice(1)} />;
  else if (view === "releases")
    page = <Releases project={item} route={route.slice(1)} />;
  else if (view === "settings") page = <Mirroring project={item} />;
  else if (view === "import") page = <ImportStatusPage project={item} />;
  else page = <EditorPages project={item} route={route} />;
  const content = (
    <Suspense fallback={<Loading variant="page" />}>{page}</Suspense>
  );
  return "visibility" in item ? (
    <ProjectMarkdown project={item.id}>{content}</ProjectMarkdown>
  ) : (
    content
  );
}
