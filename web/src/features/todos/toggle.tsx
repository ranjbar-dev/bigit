"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ListChecks, ListTodo } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { describeFailure, Retry } from "@/features/shared/form";
import { api, read } from "@/lib/api/client";

/**
 * The sidebar's "Add a to-do item" / "Mark as done" button of one issue or merge
 * request. Its query key starts with "todos", so live to-do changes refresh it.
 */
export function TodoToggle({
  project,
  kind,
  iid,
}: {
  project: number;
  kind: "issues" | "merge_requests";
  iid: number;
}) {
  const client = useQueryClient();
  const key = ["todos", "target", kind, project, iid];
  const params = { params: { path: { id: String(project), iid } } };
  const todo = useQuery({
    queryKey: key,
    queryFn: () =>
      read(
        kind === "issues"
          ? api.GET("/api/v1/projects/{id}/issues/{iid}/todo", params)
          : api.GET("/api/v1/projects/{id}/merge_requests/{iid}/todo", params),
      ),
  });
  const pending = todo.data?.pending ?? false;
  const toggle = useMutation({
    mutationFn: () => {
      if (kind === "issues")
        return read(
          pending
            ? api.DELETE("/api/v1/projects/{id}/issues/{iid}/todo", params)
            : api.POST("/api/v1/projects/{id}/issues/{iid}/todo", params),
        );
      return read(
        pending
          ? api.DELETE(
              "/api/v1/projects/{id}/merge_requests/{iid}/todo",
              params,
            )
          : api.POST("/api/v1/projects/{id}/merge_requests/{iid}/todo", params),
      );
    },
    onSuccess: (data) => {
      client.setQueryData(key, data);
      toast.success(
        data.pending ? "Added to your To-Do List" : "To-do marked as done",
      );
      return client.invalidateQueries({ queryKey: ["todos"] });
    },
    onError: (error) => {
      toast.error("The to-do couldn’t be changed. " + describeFailure(error));
    },
  });
  if (todo.isError) return <Retry error={todo.error} refetch={todo.refetch} />;
  return (
    <section
      aria-label="To-do"
      className="flex items-center justify-between gap-3"
    >
      <h2 className="font-semibold">To-do</h2>
      <Button
        variant="outline"
        className="h-9 px-3"
        disabled={todo.isPending || toggle.isPending}
        onClick={() => {
          toggle.mutate();
        }}
      >
        {pending ? <ListChecks /> : <ListTodo />}
        {pending ? "Mark as done" : "Add a to-do item"}
      </Button>
    </section>
  );
}
