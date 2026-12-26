"use client";
import { useEffect, useId, useState, type MouseEvent } from "react";
import Link from "next/link";
import * as Dialog from "@radix-ui/react-dialog";
import {
  Ellipsis,
  MessageSquarePlus,
  Pencil,
  Search,
  Trash2,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Input } from "@/components/ui/input";
import { Loading } from "@/components/ui/spinner";
import { StatusIcon } from "@/features/ci/status";
import { failureText } from "@/features/content/ui";
import { TimeAgo } from "@/features/issues/components";
import type { Project } from "@/features/issues/model";
import { Alert, Retry } from "@/features/shared/form";
import { cn } from "@/lib/utils";
import { useChangeChat, useChats } from "./chat-api";
import { chatGroups, chatLink, type Chat } from "./chat-model";
import { isActiveTask } from "./model";

type Change = { chat: Chat; action: "rename" | "delete" };

/** The project's chats: search, open, rename and delete. */
export function ChatList({
  project,
  current,
  canChat,
  onOpen,
  className,
}: {
  project: Project;
  current?: number;
  canChat: boolean;
  /** Shows a chat (`undefined`: a new one) without leaving the page. */
  onOpen: (chat: number | undefined) => void;
  className?: string;
}) {
  const [typed, setTyped] = useState("");
  const [search, setSearch] = useState("");
  const [change, setChange] = useState<Change>();
  const chats = useChats(project, search);
  useEffect(() => {
    const timer = setTimeout(() => {
      setSearch(typed.trim());
    }, 250);
    return () => {
      clearTimeout(timer);
    };
  }, [typed]);
  const open = (chat: number | undefined) => (event: MouseEvent) => {
    // A new tab or window stays the browser's business.
    if (event.ctrlKey || event.metaKey || event.shiftKey || event.altKey)
      return;
    event.preventDefault();
    onOpen(chat);
  };
  return (
    <nav
      aria-label="Chats"
      className={cn("min-w-0 overflow-y-auto p-3", className)}
    >
      {canChat && (
        <Button
          asChild
          variant="outline"
          className="mb-2 w-full justify-start px-3"
        >
          <Link
            href={chatLink(project)}
            aria-current={current === undefined ? "page" : undefined}
            onClick={open(undefined)}
          >
            <MessageSquarePlus />
            New chat
          </Link>
        </Button>
      )}
      <div className="relative mb-3">
        <Search
          size={15}
          aria-hidden
          className="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-muted"
        />
        <Input
          type="search"
          aria-label="Search chats"
          placeholder="Search chats"
          maxLength={100}
          value={typed}
          className="h-9 pl-9"
          onChange={(event) => {
            setTyped(event.target.value);
          }}
        />
      </div>
      {chats.isPending ? (
        <Loading />
      ) : chats.isError ? (
        <Retry error={chats.error} refetch={chats.refetch} />
      ) : chats.items.length === 0 ? (
        <p className="px-2 text-sm text-muted">
          {search ? "No chat contains this." : "No chats yet."}
        </p>
      ) : (
        <div className="grid gap-4">
          {chatGroups(chats.items).map((group) => (
            <section key={group.label} aria-label={group.label}>
              <h2 className="px-2 pb-1 text-xs font-medium text-muted">
                {group.label}
              </h2>
              <ul className="grid gap-0.5">
                {group.chats.map((chat) => (
                  <Row
                    key={chat.id}
                    project={project}
                    chat={chat}
                    current={chat.id === current}
                    onClick={open(chat.id)}
                    onChange={(action) => {
                      setChange({ chat, action });
                    }}
                  />
                ))}
              </ul>
            </section>
          ))}
        </div>
      )}
      {chats.hasNextPage && (
        <Button
          type="button"
          variant="ghost"
          className="mt-2 w-full"
          pending={chats.isFetchingNextPage}
          onClick={() => void chats.fetchNextPage()}
        >
          Show older chats
        </Button>
      )}
      {change && (
        <ChangeDialog
          key={change.action + String(change.chat.id)}
          project={project}
          change={change}
          onClose={() => {
            setChange(undefined);
          }}
          onDeleted={() => {
            if (change.chat.id === current) onOpen(undefined);
          }}
        />
      )}
    </nav>
  );
}

function Row({
  project,
  chat,
  current,
  onClick,
  onChange,
}: {
  project: Project;
  chat: Chat;
  current: boolean;
  onClick: (event: MouseEvent) => void;
  onChange: (action: Change["action"]) => void;
}) {
  return (
    <li
      className={cn(
        "group flex min-w-0 items-center rounded-lg hover:bg-zinc-100 dark:hover:bg-zinc-800",
        current && "bg-indigo-50 dark:bg-indigo-400/15",
      )}
    >
      <Link
        href={chatLink(project, chat.id)}
        aria-current={current ? "page" : undefined}
        className="grid min-w-0 flex-1 gap-0.5 rounded-lg px-2 py-1.5"
        onClick={onClick}
      >
        <span className="flex min-w-0 items-center gap-2 text-sm font-medium">
          <span className="truncate" title={chat.title}>
            {chat.title}
          </span>
          {isActiveTask(chat) ? (
            <StatusIcon
              kind="running"
              size={14}
              label="working"
              className="ml-auto"
            />
          ) : (
            chat.status === "failed" && (
              <StatusIcon
                kind="failed"
                size={14}
                label="failed"
                className="ml-auto"
              />
            )
          )}
        </span>
        <span className="truncate text-xs text-muted">
          {chat.created_by.name || "@" + chat.created_by.username} ·{" "}
          <TimeAgo value={chat.updated_at} />
        </span>
      </Link>
      {chat.can_manage && (
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <button
              type="button"
              aria-label={"Change chat " + chat.title}
              // Always there for touch and keyboard; quiet until needed with a mouse.
              className="mr-1 flex size-8 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted hover:bg-zinc-200 focus-visible:opacity-100 data-[state=open]:opacity-100 pointer-fine:opacity-0 pointer-fine:group-hover:opacity-100 dark:hover:bg-zinc-700"
            >
              <Ellipsis size={16} aria-hidden />
            </button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="min-w-40">
            <DropdownMenuItem
              onSelect={() => {
                onChange("rename");
              }}
            >
              <Pencil />
              Rename
            </DropdownMenuItem>
            <DropdownMenuItem
              disabled={isActiveTask(chat)}
              onSelect={() => {
                onChange("delete");
              }}
            >
              <Trash2 />
              Delete
            </DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      )}
    </li>
  );
}

function ChangeDialog({
  project,
  change: { chat, action },
  onClose,
  onDeleted,
}: {
  project: Project;
  change: Change;
  onClose: () => void;
  onDeleted: () => void;
}) {
  const id = useId();
  const [title, setTitle] = useState(chat.title);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const { rename, remove } = useChangeChat(project);
  async function apply() {
    setBusy(true);
    setError("");
    try {
      if (action === "rename") await rename(chat.id, title.trim());
      else {
        await remove(chat.id);
        toast.success("Chat deleted.");
        onDeleted();
      }
      onClose();
    } catch (failure) {
      setError(failureText(failure));
      setBusy(false);
    }
  }
  return (
    <Dialog.Root
      open
      onOpenChange={() => {
        if (!busy) onClose();
      }}
    >
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content
          className="fixed top-1/2 left-1/2 z-50 w-[min(94vw,28rem)] -translate-x-1/2 -translate-y-1/2 rounded-xl border border-line bg-panel p-6 shadow-xl"
          {...(action === "rename" ? { "aria-describedby": undefined } : {})}
        >
          <form
            method="post"
            className="grid gap-4"
            onSubmit={(event) => {
              event.preventDefault();
              if (!busy) void apply();
            }}
          >
            <Dialog.Title className="text-lg font-semibold">
              {action === "rename" ? "Rename chat" : "Delete this chat?"}
            </Dialog.Title>
            {action === "rename" ? (
              <div className="grid gap-1.5">
                <label htmlFor={id} className="font-medium">
                  Title
                </label>
                <Input
                  id={id}
                  value={title}
                  maxLength={80}
                  onChange={(event) => {
                    setTitle(event.target.value);
                  }}
                />
              </div>
            ) : (
              <Dialog.Description className="text-muted">
                The messages and answers in “{chat.title}” are deleted for
                everyone. Commits and pipelines stay.
              </Dialog.Description>
            )}
            {error && <Alert>{error}</Alert>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button
                type="button"
                variant="outline"
                disabled={busy}
                onClick={onClose}
              >
                Cancel
              </Button>
              <Button
                type="submit"
                pending={busy}
                disabled={action === "rename" && !title.trim()}
                className={cn(
                  action === "delete" && "bg-red-600 hover:bg-red-700",
                )}
              >
                {action === "rename" ? "Rename" : "Delete chat"}
              </Button>
            </div>
          </form>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}
