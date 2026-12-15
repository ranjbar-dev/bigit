"use client";
import { Suspense } from "react";
import { Loading } from "@/components/ui/spinner";
import { ProjectMarkdown } from "@/features/markdown/tools";
import { IssueDetail } from "./detail";
import { LabelsPage } from "./labels";
import { IssueList } from "./list";
import { MilestoneDetail, MilestoneEditor, MilestonesPage } from "./milestones";
import type { Group, Project } from "./model";
import { NewIssue } from "./new";
import { GroupIssueList } from "@/features/namespaces/group_lists";
import type { Owner } from "./queries";

/** Issues, labels and milestones pages under a project's or group's `/-/`. */
export function Planning({
  item,
  route,
}: {
  item: Project | Group;
  route: string[];
}) {
  const owner: Owner =
    "visibility" in item ? { kind: "project", item } : { kind: "group", item };
  const [view, argument, action] = route;
  let page;
  if (view === "labels") page = <LabelsPage owner={owner} />;
  else if (view === "milestones")
    page = !argument ? (
      <MilestonesPage owner={owner} />
    ) : argument === "new" ? (
      <MilestoneEditor owner={owner} />
    ) : action === "edit" ? (
      <MilestoneEditor owner={owner} id={Number(argument)} />
    ) : (
      <MilestoneDetail key={argument} owner={owner} id={Number(argument)} />
    );
  else if (owner.kind === "group") page = <GroupIssueList group={owner.item} />;
  else
    page = !argument ? (
      <IssueList project={owner.item} />
    ) : argument === "new" ? (
      <NewIssue project={owner.item} />
    ) : (
      <IssueDetail key={argument} project={owner.item} iid={Number(argument)} />
    );
  const content = (
    <Suspense fallback={<Loading variant="page" />}>{page}</Suspense>
  );
  return owner.kind === "project" ? (
    <ProjectMarkdown project={owner.item.id} access={owner.item}>
      {content}
    </ProjectMarkdown>
  ) : (
    content
  );
}
