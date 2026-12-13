import { ApiFailure } from "@/lib/api/client";
import { describeFailure } from "@/features/shared/form";

export type MrAction =
  | "create"
  | "update"
  | "merge"
  | "approve"
  | "rebase"
  | "suggestion"
  | "comment";

/** Explains a refused merge request action in GitLab's words. */
export function mrFailure(error: unknown, action: MrAction) {
  if (!(error instanceof ApiFailure)) return describeFailure(error);
  switch (error.status) {
    case 403:
      return action === "merge"
        ? "You are not allowed to merge into the target branch."
        : action === "approve"
          ? "You can’t approve this merge request. Authors can’t approve their own changes, and approvers need at least the Developer role."
          : "You don’t have permission to do that. Labels, assignees, reviewers and the milestone need at least the Developer role.";
    case 404:
      return "This merge request no longer exists, or you no longer have access to it.";
    case 409:
      switch (action) {
        case "create":
          return "An open merge request already exists for these branches.";
        case "merge":
          return "The source branch changed or another merge is in progress. The latest state has been loaded; review it and try again.";
        case "approve":
          return "New commits were pushed. The latest changes have been loaded; review them and approve again.";
        case "rebase":
          return "The rebase has conflicts. Resolve them locally and push the source branch.";
        case "suggestion":
          return "This suggestion can’t be applied: it was already applied, is outdated, or the lines changed since.";
        default:
          return "This project is archived, or the merge request changed. Reload and try again.";
      }
    case 422:
      return action === "create"
        ? "The source branch has nothing to merge into the target branch, or their histories are unrelated."
        : action === "merge"
          ? "This merge request can’t be merged yet. Check the merge checks."
          : "The change was rejected. Reload and try again.";
  }
  return describeFailure(error);
}
