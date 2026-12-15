"use client";
import { Suspense } from "react";
import { Loading } from "@/components/ui/spinner";
import type { Group, Project } from "@/features/issues/model";
import { PackageList, PackagePage } from "@/features/packages/pages";
import { RegistryList, RepositoryPage } from "./repositories";
import { GroupRegistrySettings, ProjectRegistrySettings } from "./settings";
import { TagPage } from "./tag";

/** Deploy > Container registry / Package registry pages (route checked by `registryRoute`). */
export function RegistryPages({
  project,
  route,
}: {
  project: Project;
  route: string[];
}) {
  const [view, argument, , tag] = route;
  let page;
  if (view === "settings") page = <ProjectRegistrySettings project={project} />;
  else if (view === "packages")
    page = argument ? (
      <PackagePage key={argument} project={project} id={Number(argument)} />
    ) : (
      <PackageList project={project} />
    );
  else if (!argument) page = <RegistryList project={project} />;
  else if (tag)
    page = (
      <TagPage
        key={argument + "/" + tag}
        project={project}
        repository={Number(argument)}
        tag={tag}
      />
    );
  else
    page = (
      <RepositoryPage key={argument} project={project} id={Number(argument)} />
    );
  return <Suspense fallback={<Loading variant="page" />}>{page}</Suspense>;
}

export function GroupRegistryPages({ group }: { group: Group }) {
  return <GroupRegistrySettings group={group} />;
}
