"use client";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { api, ApiFailure, read, type Models } from "@/lib/api/client";
import { describeFailure } from "@/features/shared/form";
import type { Issue, Project } from "./model";
import { keys } from "./queries";

/** Explains a refused issue update in GitLab's words. */
export function updateFailure(error: unknown) {
  if (error instanceof ApiFailure)
    switch (error.status) {
      case 403:
        return "You need at least the Reporter role to change assignees, labels, the milestone or the due date.";
      case 404:
        return "This issue no longer exists, or you no longer have access to it.";
      case 409:
        return "This project is archived and read-only.";
      case 400:
        return "The change was rejected. A label or milestone may have been removed; reload and try again.";
    }
  return describeFailure(error);
}

/**
 * Patches an issue. `optimistic` is shown immediately and rolled back, with a
 * toast, if the server refuses the change.
 */
export function useUpdateIssue(project: Project, iid: number) {
  const client = useQueryClient();
  const key = keys.issue(project.id, iid);
  return useMutation({
    mutationFn: ({
      body,
    }: {
      body: Models["UpdateIssue"];
      optimistic?: Partial<Issue>;
    }) =>
      read(
        api.PATCH("/api/v1/projects/{id}/issues/{iid}", {
          params: { path: { id: String(project.id), iid } },
          body,
        }),
      ),
    onMutate: async ({ optimistic }) => {
      await client.cancelQueries({ queryKey: key });
      const previous = client.getQueryData<Issue>(key);
      if (previous && optimistic)
        client.setQueryData<Issue>(key, { ...previous, ...optimistic });
      return { previous };
    },
    onError: (error, _vars, context) => {
      if (context?.previous) client.setQueryData(key, context.previous);
      toast.error(updateFailure(error));
    },
    onSuccess: (issue) => {
      client.setQueryData(key, issue);
    },
    onSettled: async () => {
      await Promise.all([
        client.invalidateQueries({
          queryKey: ["discussions", "issue", project.id, iid],
        }),
        client.invalidateQueries({ queryKey: keys.issues(project.id) }),
        client.invalidateQueries({ queryKey: ["milestones"] }),
        client.invalidateQueries({ queryKey: ["todos"] }),
      ]);
    },
  });
}
