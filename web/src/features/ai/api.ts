"use client";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { toast } from "sonner";
import { api, ApiFailure, failure, read } from "@/lib/api/client";
import { describeFailure, rateLimited } from "@/features/shared/form";
import { useLiveFallback, useLiveUpdates } from "@/features/shared/events";
import { LogModel } from "@/features/ci/log";
import {
  canReadAi,
  isActiveTask,
  type AiTask,
  type CreateAiTask,
} from "./model";

type ProjectRef = { id: number; access_level: number; archived: boolean };

export const aiKeys = {
  all: (project: number) => ["ai", project] as const,
  settings: (project: number) => ["ai", project, "settings"] as const,
  tasks: (project: number) => ["ai", project, "tasks"] as const,
  list: (project: number, query: object) =>
    ["ai", project, "tasks", "list", query] as const,
  task: (project: number, id: number) =>
    ["ai", project, "tasks", "one", id] as const,
  log: (project: number, id: number) =>
    ["ai", project, "tasks", "log", id] as const,
  chats: (project: number) => ["ai", project, "chats"] as const,
  admin: ["admin", "ai"] as const,
};

const path = (project: number) => ({ id: String(project) });

/**
 * The project's AI settings (Reporter+). Hidden or below Reporter: the query
 * is not run and nothing AI-related is shown.
 */
export function useAiSettings(project: ProjectRef, enabled = true) {
  return useQuery({
    queryKey: aiKeys.settings(project.id),
    enabled: enabled && canReadAi(project),
    staleTime: 60_000,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/ai/settings", {
          params: { path: path(project.id) },
        }),
      ),
  });
}

/** The messages for refused task requests (docs/API.md, AI assist). */
export function aiFailure(error: unknown) {
  if (error instanceof ApiFailure) {
    switch (error.status) {
      case 403:
        return "AI assist is turned off or paused, or this kind of task is not allowed in this project.";
      case 409:
        return (
          error.detail ??
          "An AI task is already working on this, or the project is archived."
        );
      case 422:
        return (
          error.detail ??
          "AI can’t work on this item: it may be closed, confidential, or not failed."
        );
      case 429:
        return rateLimited(error);
    }
  }
  return describeFailure(error);
}

function invalidateTasks(client: QueryClient, project: number) {
  // A chat's turns are tasks: stopping or repeating one changes the chat.
  void client.invalidateQueries({ queryKey: aiKeys.chats(project) });
  return client.invalidateQueries({ queryKey: aiKeys.tasks(project) });
}

/** `POST /projects/:id/ai/tasks`; refusals show a toast (409 and 429 included). */
export function useStartTask(project: { id: number }) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (body: CreateAiTask) =>
      read(
        api.POST("/api/v1/projects/{id}/ai/tasks", {
          params: { path: path(project.id) },
          body,
        }),
      ),
    onSuccess: (task) => {
      client.setQueryData(aiKeys.task(project.id, task.id), task);
      void invalidateTasks(client, project.id);
    },
    onError: (error) => {
      toast.error(aiFailure(error));
    },
  });
}

/**
 * Refreshes the tasks of `jobs` (their agent jobs' `job:<id>` topics) and
 * calls `onChange` for each update; a resync refreshes everything. The topics
 * come from tasks already loaded, so they catch up once the stream carries
 * them. While an active task is not followed live (no job yet, or the stream
 * is refused or reconnecting) the tasks are checked every few seconds.
 */
export function useLiveTasks(
  project: { id: number },
  tasks: Pick<AiTask, "job_id" | "status">[],
  onChange?: (topic: string, change: string) => void,
) {
  const client = useQueryClient();
  const active = tasks.filter((task) => isActiveTask(task));
  const topics = active
    .filter((task) => task.job_id)
    .slice(0, 40)
    .map((task) => "job:" + String(task.job_id));
  useLiveUpdates(
    topics,
    ({ topic, change }) => {
      void invalidateTasks(client, project.id);
      onChange?.(topic, change);
    },
    { catchUp: true },
  );
  const followed = active.length > 0 && topics.length === active.length;
  const poll = useLiveFallback(followed ? topics : [], active.length > 0);
  useEffect(() => {
    if (!poll) return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible")
        void invalidateTasks(client, project.id);
    }, poll);
    return () => {
      clearInterval(timer);
    };
  }, [poll, client, project.id]);
}

/** One task, refreshed live while it runs. */
export function useTask(project: { id: number }, id: number | undefined) {
  const task = useQuery({
    queryKey: aiKeys.task(project.id, id ?? 0),
    enabled: id !== undefined,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/ai/tasks/{task_id}", {
          params: { path: { ...path(project.id), task_id: id ?? 0 } },
        }),
      ),
  });
  useLiveTasks(project, task.data ? [task.data] : []);
  return task;
}

/** The newest tasks on one target (for the buttons' progress), live. */
export function useTargetTasks(
  project: ProjectRef,
  target: { type: string; id?: number },
  enabled = true,
) {
  const query = {
    target_type: target.type,
    target_id: target.id,
    per_page: 5,
  };
  const tasks = useQuery({
    queryKey: aiKeys.list(project.id, query),
    enabled: enabled && canReadAi(project),
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/ai/tasks", {
          params: { path: path(project.id), query },
        }),
      ),
  });
  useLiveTasks(project, tasks.data ?? []);
  return tasks;
}

export const PAGE_SIZE = 20;

/** The project's tasks, newest first (keyset on id: the next page starts below the last id). */
export function useTaskList(project: ProjectRef, status?: string) {
  const list = useInfiniteQuery({
    queryKey: aiKeys.list(project.id, { status: status ?? null }),
    initialPageParam: 0,
    queryFn: async ({ pageParam }) => {
      const data = await read(
        api.GET("/api/v1/projects/{id}/ai/tasks", {
          params: {
            path: path(project.id),
            query: {
              status,
              cursor: pageParam || undefined,
              per_page: PAGE_SIZE,
            },
          },
        }),
      );
      return {
        data,
        next: data.length === PAGE_SIZE ? data[data.length - 1].id : undefined,
      };
    },
    getNextPageParam: (page) => page.next,
  });
  const items = list.data?.pages.flatMap((page) => page.data) ?? [];
  useLiveTasks(project, items);
  return { ...list, items };
}

export function useTaskAction(project: { id: number }) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: ({
      task,
      action,
    }: {
      task: AiTask;
      action: "cancel" | "retry";
    }): Promise<AiTask> => {
      const params = { path: { ...path(project.id), task_id: task.id } };
      return action === "cancel"
        ? read(
            api.POST("/api/v1/projects/{id}/ai/tasks/{task_id}/cancel", {
              params,
            }),
          )
        : read(
            api.POST("/api/v1/projects/{id}/ai/tasks/{task_id}/retry", {
              params,
            }),
          );
    },
    onSuccess: (updated) => {
      client.setQueryData(aiKeys.task(project.id, updated.id), updated);
      void invalidateTasks(client, project.id);
    },
    onError: (error, { action }) => {
      toast.error(
        error instanceof ApiFailure && error.status === 409
          ? action === "cancel"
            ? "This task has already finished."
            : "This task is still running. Cancel it before retrying."
          : aiFailure(error),
      );
    },
  });
}

/** How often a running log is read while live updates do not carry it. */
const LOG_POLL_MS = 2000;

/**
 * The agent job's log (`GET …/ai/tasks/:id/log`, the last 4 MiB) in a
 * `LogModel` for the job log viewer. It is read again on every `trace` or
 * state event of the job; text that extends what was read is appended, so the
 * viewer keeps its place, otherwise (the 4 MiB window moved) it starts over.
 */
export function useTaskLog(project: { id: number }, task: AiTask | undefined) {
  const model = useRef<LogModel>(null);
  model.current ??= new LogModel();
  const text = useRef("");
  const running = useRef(false);
  const again = useRef(false);
  const alive = useRef(true);
  const [state, setState] = useState<{
    model: LogModel;
    version: number;
    loaded: boolean;
    bytes: number;
    error?: unknown;
  }>(() => ({
    model: model.current ?? new LogModel(),
    version: 0,
    loaded: false,
    bytes: 0,
  }));
  const id = task?.id;
  const active = task ? isActiveTask(task) : false;
  // Read through a function: the flags change while a request is in flight.
  const more = () => again.current && alive.current;
  const pump = useCallback(async () => {
    if (id === undefined) return;
    if (running.current) {
      again.current = true;
      return;
    }
    running.current = true;
    try {
      do {
        again.current = false;
        const { response, data, error } = await api.GET(
          "/api/v1/projects/{id}/ai/tasks/{task_id}/log",
          {
            params: { path: { ...path(project.id), task_id: id } },
            parseAs: "text",
          },
        );
        if (!alive.current) return;
        if (!response.ok) throw failure(response, error);
        // An empty log comes back without a body (openapi-fetch: no data).
        const body = data ?? "";
        let log = model.current ?? new LogModel();
        if (body.startsWith(text.current))
          log.append(body.slice(text.current.length));
        else {
          log = new LogModel();
          log.append(body);
        }
        model.current = log;
        text.current = body;
        if (!active) log.finish();
        setState({
          model: log,
          version: log.version,
          loaded: true,
          bytes: body.length,
        });
      } while (more());
    } catch (error) {
      if (alive.current)
        setState((current) => ({ ...current, loaded: true, error }));
    } finally {
      running.current = false;
    }
  }, [project.id, id, active]);
  useEffect(() => {
    alive.current = true;
    void pump();
    return () => {
      alive.current = false;
    };
  }, [pump]);
  const topics = task?.job_id && active ? ["job:" + String(task.job_id)] : [];
  // Catch up once the stream carries the job (a line written between the
  // first read and the subscription would otherwise wait for the next one).
  useLiveUpdates(
    topics,
    () => {
      void pump();
    },
    { catchUp: true },
  );
  // While the stream does not carry the job (refused, reconnecting), a running
  // log is read every few seconds, like GitLab's job log polling.
  const poll = useLiveFallback(topics, active, LOG_POLL_MS);
  useEffect(() => {
    if (poll === false) return;
    const timer = setInterval(() => {
      void pump();
    }, poll);
    return () => {
      clearInterval(timer);
    };
  }, [poll, pump]);
  return { ...state, refresh: pump };
}
