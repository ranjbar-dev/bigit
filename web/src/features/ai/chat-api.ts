"use client";
import { useCallback, useEffect } from "react";
import {
  keepPreviousData,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { toast } from "sonner";
import { api, ApiFailure, complete, read } from "@/lib/api/client";
import { useLiveFallback, useLiveUpdates } from "@/features/shared/events";
import { aiFailure, aiKeys } from "./api";
import { chatTopics, chatWorking, type OutgoingMessage } from "./chat-model";

type ProjectRef = { id: number };
const path = (project: ProjectRef) => ({ id: String(project.id) });

const PAGE = 20;

/** The project's chats, newest first (kept live by the page's `ai_tasks` area). */
export function useChats(project: ProjectRef, search = "") {
  const list = useInfiniteQuery({
    queryKey: [...aiKeys.chats(project.id), "list", search],
    placeholderData: keepPreviousData,
    initialPageParam: 0,
    queryFn: async ({ pageParam }) => {
      const data = await read(
        api.GET("/api/v1/projects/{id}/ai/chats", {
          params: {
            path: path(project),
            query: {
              cursor: pageParam || undefined,
              per_page: PAGE,
              search: search || undefined,
            },
          },
        }),
      );
      return {
        data,
        next: data.length === PAGE ? data[data.length - 1].id : undefined,
      };
    },
    getNextPageParam: (page) => page.next,
  });
  return {
    ...list,
    items: list.data?.pages.flatMap((page) => page.data) ?? [],
  };
}

/**
 * One chat, refreshed while its agent works and while the pipelines of its
 * commits run; polled only while the event stream does not carry them.
 */
export function useChat(project: ProjectRef, id: number | undefined) {
  const client = useQueryClient();
  const chat = useQuery({
    queryKey: [...aiKeys.chats(project.id), "one", id ?? 0],
    enabled: id !== undefined,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/ai/chats/{chat_id}", {
          params: { path: { ...path(project), chat_id: id ?? 0 } },
        }),
      ),
  });
  const refresh = useCallback(
    () => client.invalidateQueries({ queryKey: aiKeys.chats(project.id) }),
    [client, project.id],
  );
  const topics = chat.data ? chatTopics(project.id, chat.data) : [];
  useLiveUpdates(
    topics,
    ({ change }) => {
      // The running log is followed by the step list itself.
      if (change !== "trace") void refresh();
    },
    { catchUp: true },
  );
  const poll = useLiveFallback(
    topics,
    !!chat.data && chatWorking(chat.data),
    4000,
  );
  useEffect(() => {
    if (!poll) return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") void refresh();
    }, poll);
    return () => {
      clearInterval(timer);
    };
  }, [poll, refresh]);
  return { ...chat, refresh };
}

/** What the composer offers and what is left of the plan (only for writers). */
export function useChatOptions(project: ProjectRef, enabled: boolean) {
  return useQuery({
    // Under `chats`: refreshed with them, so the meters move when a turn ends.
    queryKey: [...aiKeys.chats(project.id), "options"],
    enabled,
    refetchInterval: 60_000,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/ai/chat_options", {
          params: { path: path(project) },
        }),
      ),
  });
}

/** Sends a message: to `chat`, or as the start of a new one. */
export function useSendMessage(project: ProjectRef, chat: number | undefined) {
  const client = useQueryClient();
  return useMutation({
    mutationFn: (body: OutgoingMessage) =>
      chat === undefined
        ? read(
            api.POST("/api/v1/projects/{id}/ai/chats", {
              params: { path: path(project) },
              body,
            }),
          )
        : read(
            api.POST("/api/v1/projects/{id}/ai/chats/{chat_id}/messages", {
              params: { path: { ...path(project), chat_id: chat } },
              body,
            }),
          ),
    onSuccess: (detail) => {
      client.setQueryData(
        [...aiKeys.chats(project.id), "one", detail.chat.id],
        detail,
      );
      void client.invalidateQueries({ queryKey: aiKeys.chats(project.id) });
    },
    onError: (error) => {
      const status = error instanceof ApiFailure ? error.status : 0;
      toast.error(
        status === 409
          ? "The AI is still working on the last message. Wait for it or stop it."
          : status === 422
            ? "This repository has no commits yet. Push a first commit, then start a chat."
            : status === 403
              ? "You can’t write in this chat: AI chat is off, or you can’t push to the default branch."
              : aiFailure(error),
      );
    },
  });
}

/** Renames or deletes a chat; the caller shows what went wrong. */
export function useChangeChat(project: ProjectRef) {
  const client = useQueryClient();
  const refresh = () =>
    client.invalidateQueries({ queryKey: aiKeys.chats(project.id) });
  const at = (chat: number) => ({
    params: { path: { ...path(project), chat_id: chat } },
  });
  return {
    rename: async (chat: number, title: string) => {
      await read(
        api.PATCH("/api/v1/projects/{id}/ai/chats/{chat_id}", {
          ...at(chat),
          body: { title },
        }),
      );
      await refresh();
    },
    remove: async (chat: number) => {
      await complete(
        api.DELETE("/api/v1/projects/{id}/ai/chats/{chat_id}", at(chat)),
      );
      client.removeQueries({
        queryKey: [...aiKeys.chats(project.id), "one", chat],
      });
      await refresh();
    },
  };
}
