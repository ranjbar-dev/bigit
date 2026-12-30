"use client";
import Link from "next/link";
import { ChevronRight, Lock } from "lucide-react";
import type { Models } from "@/lib/api/client";
import { PipelineStatus } from "@/features/ci/commit";
import { AvatarStack, EntityAvatar } from "@/features/shared/avatar";
import { Panel } from "@/features/shared/form";

export type Resource = Models["Project"] | Models["Group"];

export const roles = new Map([
  [10, "Guest"],
  [20, "Reporter"],
  [30, "Developer"],
  [40, "Maintainer"],
  [50, "Owner"],
]);

/**
 * Rows of projects or groups with their members, the viewer's own role and,
 * for projects, the default branch's newest pipeline (GitLab's project list).
 * The name's link covers the row; the pipeline icon (a link of its own) and
 * the avatars (with their names as tooltips) lie above it.
 */
export function ResourceList({ items }: { items: Resource[] }) {
  return (
    <Panel className="p-0 sm:p-0">
      <ul className="divide-y divide-line">
        {items.map((item) => {
          const role = roles.get(item.access_level);
          return (
            <li
              key={item.id}
              className="relative flex items-center gap-4 p-4 transition-colors first:rounded-t-xl last:rounded-b-xl hover:bg-zinc-100 dark:hover:bg-zinc-800"
            >
              <EntityAvatar
                entity={item}
                kind={"visibility" in item ? "project" : "group"}
                size={40}
              />
              <div className="grid min-w-0 flex-1 gap-0.5">
                <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
                  <Link
                    href={"/" + item.full_path}
                    className="font-semibold wrap-anywhere after:absolute after:inset-0 after:content-['']"
                  >
                    {item.name}
                  </Link>
                  {"visibility" in item && role && (
                    <span className="rounded-full border border-line px-2 py-0.5 text-xs text-muted">
                      {role}
                    </span>
                  )}
                </span>
                <span className="text-xs text-muted wrap-anywhere">
                  {item.full_path}
                </span>
              </div>
              {"archived" in item && item.archived && (
                <span className="text-xs text-muted">Archived</span>
              )}
              {"last_pipeline" in item && item.last_pipeline && (
                <div className="relative inline-flex">
                  <PipelineStatus
                    project={item}
                    pipeline={item.last_pipeline}
                  />
                </div>
              )}
              {item.members && (
                // As wide as a full stack, so the icons before it line up.
                <div className="hidden min-w-24 justify-end sm:flex">
                  <AvatarStack
                    users={item.members.users}
                    total={item.members.count}
                    max={4}
                    label={"Members of " + item.name}
                    className="relative"
                  />
                </div>
              )}
              {"visibility" in item && (
                <span className="flex items-center gap-1 text-xs text-muted capitalize">
                  {item.visibility === "private" && <Lock size={13} />}
                  {item.visibility}
                </span>
              )}
              <ChevronRight className="text-muted" size={16} />
            </li>
          );
        })}
      </ul>
    </Panel>
  );
}
