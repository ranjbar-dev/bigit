"use client";
import Link from "next/link";
import { NotFound } from "@/features/issues/components";
import { LfsSettings } from "@/features/mirrors/lfs";
import { SettingsBlock, SettingsPage } from "@/features/shared/settings";
import { link, type Project } from "./model";
import { ProtectedRefs } from "./refs";
import { DeployKeys } from "./deploy_keys";
import { DeployTokens } from "./tokens";

/**
 * `/<project>/-/settings/repository` (GitLab: Settings > Repository), for
 * Maintainers and Owners, with GitLab's blocks in GitLab's order.
 */
export function RepositorySettings({ project }: { project: Project }) {
  if (project.access_level < 40) return <NotFound what="page" />;
  return (
    <SettingsPage path={project.full_path} page="Repository">
      <SettingsBlock
        id="mirroring"
        title="Mirroring repositories"
        description="Set up your project to automatically push and pull changes to and from another repository."
      >
        <p className="max-w-2xl text-sm">
          Push and pull mirrors, their credentials and their last status have a
          page of their own.{" "}
          <Link
            href={link(project, "settings", "mirroring")}
            className="text-accent underline underline-offset-2"
          >
            Go to Mirroring repositories
          </Link>
        </p>
      </SettingsBlock>
      <SettingsBlock
        id="protected-branches"
        title="Protected branches"
        description="Keep stable branches secure and force developers to use merge requests."
      >
        <ProtectedRefs project={project} kind="branch" />
      </SettingsBlock>
      <SettingsBlock
        id="protected-tags"
        title="Protected tags"
        description="Limit access to creating and updating tags."
      >
        <ProtectedRefs project={project} kind="tag" />
      </SettingsBlock>
      <SettingsBlock
        id="deploy-keys"
        title="Deploy keys"
        description="Add deploy keys to grant read or read-write access to this repository over SSH."
      >
        <DeployKeys project={project} />
      </SettingsBlock>
      {project.access_level >= 50 && (
        <SettingsBlock
          id="deploy-tokens"
          title="Deploy tokens"
          description="Deploy tokens allow access to packages, your repository and registry images."
        >
          <DeployTokens project={project} />
        </SettingsBlock>
      )}
      <SettingsBlock
        id="lfs"
        title="Git Large File Storage (LFS)"
        description="Store large files such as audio, video and graphics outside the Git repository."
      >
        <LfsSettings project={project} embedded />
      </SettingsBlock>
    </SettingsPage>
  );
}
