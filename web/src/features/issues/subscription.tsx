"use client";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Bell, BellOff } from "lucide-react";
import { toast } from "sonner";
import { describeFailure, Retry } from "@/features/shared/form";
import { api, read } from "@/lib/api/client";

type Target = "issues" | "merge_requests";

/**
 * The sidebar "Notifications" switch: subscribe to or unsubscribe from every
 * notification about one issue or merge request (GitLab's toggle).
 */
export function NotificationsToggle({
  project,
  kind,
  iid,
  disabled = false,
}: {
  project: number;
  kind: Target;
  iid: number;
  disabled?: boolean;
}) {
  const client = useQueryClient();
  const key = ["subscription", kind, project, iid];
  const path = { id: String(project), iid };
  const subscription = useQuery({
    queryKey: key,
    queryFn: () =>
      kind === "issues"
        ? read(
            api.GET("/api/v1/projects/{id}/issues/{iid}/subscription", {
              params: { path },
            }),
          )
        : read(
            api.GET("/api/v1/projects/{id}/merge_requests/{iid}/subscription", {
              params: { path },
            }),
          ),
  });
  const toggle = useMutation({
    mutationFn: (subscribe: boolean) => {
      const params = { params: { path } };
      if (kind === "issues")
        return read(
          subscribe
            ? api.POST("/api/v1/projects/{id}/issues/{iid}/subscribe", params)
            : api.POST(
                "/api/v1/projects/{id}/issues/{iid}/unsubscribe",
                params,
              ),
        );
      return read(
        subscribe
          ? api.POST(
              "/api/v1/projects/{id}/merge_requests/{iid}/subscribe",
              params,
            )
          : api.POST(
              "/api/v1/projects/{id}/merge_requests/{iid}/unsubscribe",
              params,
            ),
      );
    },
    onSuccess: (data) => {
      client.setQueryData(key, data);
      toast.success(
        data.subscribed
          ? "Notifications turned on"
          : "Notifications turned off",
      );
    },
    onError: (error) => {
      toast.error(
        "Notifications couldn’t be changed. " + describeFailure(error),
      );
    },
  });
  if (subscription.isError)
    return <Retry error={subscription.error} refetch={subscription.refetch} />;
  const on = subscription.data?.subscribed ?? false;
  const Icon = on ? Bell : BellOff;
  return (
    <section aria-label="Notifications" className="grid gap-2">
      <div className="flex items-center justify-between gap-3">
        <h2 className="inline-flex items-center gap-1.5 font-semibold">
          <Icon size={15} aria-hidden className="text-muted" />
          Notifications
        </h2>
        <button
          type="button"
          role="switch"
          aria-checked={on}
          aria-label="Notifications"
          disabled={disabled || subscription.isPending || toggle.isPending}
          onClick={() => {
            toggle.mutate(!on);
          }}
          className={
            "relative inline-flex h-6 w-11 shrink-0 cursor-pointer items-center rounded-full transition-colors focus-visible:ring-2 focus-visible:ring-accent focus-visible:ring-offset-2 focus-visible:outline-none disabled:cursor-not-allowed disabled:opacity-50 " +
            (on ? "bg-indigo-600" : "bg-zinc-300 dark:bg-zinc-600")
          }
        >
          <span
            aria-hidden
            className={
              "inline-block size-5 rounded-full bg-white shadow transition-transform " +
              (on ? "translate-x-5" : "translate-x-0.5")
            }
          />
        </button>
      </div>
    </section>
  );
}
