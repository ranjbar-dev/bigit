"use client";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type CSSProperties,
  type DragEvent,
  type ReactNode,
  type RefObject,
} from "react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import {
  ArrowDown,
  ChevronRight,
  Copy,
  FilePenLine,
  FileText,
  GitCommitHorizontal,
  MessagesSquare,
  PanelRight,
  Pencil,
  Play,
  RotateCw,
  Search,
  SquareTerminal,
  Upload,
  Wrench,
  type LucideIcon,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Loading, Spinner } from "@/components/ui/spinner";
import { UserAvatar } from "@/features/shared/avatar";
import { Panel, Retry } from "@/features/shared/form";
import { Breadcrumbs, NotFound } from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { link } from "@/features/repository/model";
import { useJobAction } from "@/features/ci/api";
import {
  ciPermissions,
  isActive,
  jobLink,
  pipelineLink,
  statusKind,
  STATUSES,
} from "@/features/ci/model";
import { StatusIcon } from "@/features/ci/status";
import { useHydrated } from "@/features/shared/hydrated";
import { cn } from "@/lib/utils";
import { useAiSettings, useTaskAction, useTaskLog } from "./api";
import { useChat, useChatOptions } from "./chat-api";
import { Composer, FileChip, type ComposerHandle } from "./chat-composer";
import { ChatList } from "./chat-list";
import {
  activeTurn,
  agentSteps,
  chatContext,
  chatFromPath,
  chatLink,
  deployedJobs,
  effortLabel,
  liveContext,
  MAX_FIXES,
  modelName,
  pipelineSummary,
  toolLabel,
  type ChatJob,
  type ChatPipeline,
  type ChatTurn,
  type Step,
} from "./chat-model";
import { AiStatusBadge } from "./components";
import {
  aiSettingsLink,
  canConfigureAi,
  formatCost,
  isActiveTask,
  taskDuration,
  taskLink,
} from "./model";
import { Pin, Preview, type PreviewHandle } from "./preview";
import type { PageNote } from "./preview-model";
import { Availability } from "./tasks";

/** The page fills the window below the header; the conversation scrolls inside it. */
const FRAME =
  "flex h-[calc(100dvh-var(--shell-top))] min-h-[26rem] min-w-0 flex-col";
const COLUMN = "mx-auto w-full max-w-3xl min-w-0";

const LAYOUT = "bgit.ai-chat.layout";
type Layout = {
  /** The preview is open. */
  preview: boolean;
  /** Share of the width the chat has next to the preview, in percent. */
  chat: number;
};
const MIN_CHAT = 25;
const MAX_CHAT = 70;
function storedLayout(): Layout {
  const layout = { preview: false, chat: 38 };
  try {
    const value: unknown = JSON.parse(localStorage.getItem(LAYOUT) ?? "{}");
    if (value && typeof value === "object") {
      if ("preview" in value) layout.preview = value.preview === true;
      if ("chat" in value && typeof value.chat === "number")
        layout.chat = Math.min(MAX_CHAT, Math.max(MIN_CHAT, value.chat));
    }
  } catch {
    // Private browsing or a broken value: the defaults.
  }
  return layout;
}

/**
 * `/-/ai/chat[/<id>]`: talk to the AI, which commits to the default branch, next
 * to the project's site. Changing between chats changes the address without
 * leaving the page, so the site stays where it is.
 */
export function AiChatPage({ project, id }: { project: Project; id?: number }) {
  const pathname = usePathname();
  const [first] = useState(pathname);
  // `id` belongs to the address the page was loaded with.
  const current = pathname === first ? id : chatFromPath(pathname);
  const settings = useAiSettings(project);
  const canChat = settings.data?.can_chat ?? false;
  const hydrated = useHydrated();
  const composer = useRef<ComposerHandle>(null);
  const preview = useRef<PreviewHandle>(null);
  const split = useRef<HTMLDivElement>(null);
  const [listOpen, setListOpen] = useState(false);
  const [changed, setChanged] = useState<Partial<Layout>>({});
  const [expanded, setExpanded] = useState(false);
  /** What small screens show. */
  const [tab, setTab] = useState<"chat" | "preview">("chat");
  const [notes, setNotes] = useState<PageNote[]>([]);
  const [dragging, setDragging] = useState(false);
  const layout: Layout = {
    ...(hydrated ? storedLayout() : { preview: false, chat: 38 }),
    ...changed,
  };
  const showPreview = canChat && layout.preview;
  function change(next: Partial<Layout>) {
    setChanged((now) => ({ ...now, ...next }));
    try {
      localStorage.setItem(LAYOUT, JSON.stringify({ ...layout, ...next }));
    } catch {
      // It holds for this page only.
    }
  }
  function openChat(chat: number | undefined) {
    setListOpen(false);
    setTab("chat");
    if (chat === current) return;
    window.history.pushState(null, "", chatLink(project, chat));
  }
  const resize = (x: number) => {
    const box = split.current?.getBoundingClientRect();
    if (box)
      change({
        chat: Math.min(
          MAX_CHAT,
          Math.max(
            MIN_CHAT,
            Math.round(((x - box.left) / box.width) * 1000) / 10,
          ),
        ),
      });
  };
  return (
    // Drafts live in this page's own state: refreshed data never disturbs them.
    <div className={FRAME} data-live-ignore="">
      <div className="flex min-h-12 shrink-0 items-center gap-2 border-b border-line px-3 py-1.5 sm:px-4">
        <div className="min-w-0 flex-1 max-sm:hidden">
          <ChatCrumbs project={project} id={current} />
        </div>
        {showPreview && (
          <div
            role="group"
            aria-label="Show"
            className="mr-auto flex rounded-lg border border-line p-0.5 lg:hidden"
          >
            {(["chat", "preview"] as const).map((value) => (
              <button
                key={value}
                type="button"
                aria-pressed={tab === value}
                className={cn(
                  "h-8 cursor-pointer rounded-md px-3 text-sm font-medium",
                  tab === value && "bg-indigo-600 text-white",
                )}
                onClick={() => {
                  setTab(value);
                }}
              >
                {value === "chat"
                  ? "Chat" +
                    (notes.length > 0 ? " (" + String(notes.length) + ")" : "")
                  : "Site"}
              </button>
            ))}
          </div>
        )}
        <Button
          type="button"
          variant="outline"
          className={cn(
            "h-9 shrink-0 px-3 max-sm:ml-auto",
            !showPreview && "lg:hidden",
          )}
          aria-expanded={listOpen}
          onClick={() => {
            setListOpen((open) => !open);
          }}
        >
          <MessagesSquare />
          Chats
        </Button>
        {canChat && (
          <Button
            type="button"
            variant="outline"
            className={cn(
              "h-9 shrink-0 px-3",
              showPreview &&
                "border-accent bg-indigo-50 text-accent hover:bg-indigo-100 dark:bg-indigo-400/15 dark:hover:bg-indigo-400/25",
            )}
            aria-pressed={showPreview}
            onClick={() => {
              setExpanded(false);
              setTab(showPreview ? "chat" : "preview");
              change({ preview: !showPreview });
            }}
          >
            <PanelRight />
            <span className="max-sm:sr-only">Site preview</span>
          </Button>
        )}
      </div>
      <div className="relative flex min-h-0 flex-1">
        <ChatList
          project={project}
          current={current}
          canChat={canChat}
          onOpen={openChat}
          className={cn(
            "w-72 max-w-[85vw] shrink-0 border-r border-line bg-panel max-lg:absolute max-lg:inset-y-0 max-lg:left-0 max-lg:z-20 max-lg:shadow-xl lg:w-64 lg:bg-transparent",
            !listOpen && (showPreview ? "hidden" : "max-lg:hidden"),
          )}
        />
        {listOpen && (
          <button
            type="button"
            aria-label="Close the list of chats"
            className="absolute inset-0 z-10 bg-black/30 lg:hidden"
            onClick={() => {
              setListOpen(false);
            }}
          />
        )}
        <div ref={split} className="flex min-h-0 min-w-0 flex-1">
          <ChatPane
            key={current ?? "new"}
            project={project}
            id={current}
            composer={composer}
            preview={preview}
            notes={notes}
            onNotes={setNotes}
            onSent={openChat}
            className={cn(
              showPreview && "lg:w-(--chat) lg:flex-none",
              showPreview && tab === "preview" && "max-lg:hidden",
              showPreview && expanded && "lg:hidden",
            )}
            style={{ "--chat": String(layout.chat) + "%" } as CSSProperties}
          />
          {showPreview && settings.data && (
            <>
              <div
                role="separator"
                aria-label="Width of the chat"
                aria-orientation="vertical"
                aria-valuemin={MIN_CHAT}
                aria-valuemax={MAX_CHAT}
                aria-valuenow={Math.round(layout.chat)}
                tabIndex={0}
                className={cn(
                  "w-1.5 shrink-0 cursor-col-resize touch-none border-l border-line outline-none hover:bg-accent/40 focus-visible:bg-accent max-lg:hidden",
                  dragging && "bg-accent",
                  expanded && "lg:hidden",
                )}
                onPointerDown={(event) => {
                  event.preventDefault();
                  event.currentTarget.setPointerCapture(event.pointerId);
                  setDragging(true);
                }}
                onPointerMove={(event) => {
                  if (dragging) resize(event.clientX);
                }}
                onPointerUp={() => {
                  setDragging(false);
                }}
                onPointerCancel={() => {
                  setDragging(false);
                }}
                onKeyDown={(event) => {
                  const step =
                    event.key === "ArrowLeft"
                      ? -2
                      : event.key === "ArrowRight"
                        ? 2
                        : 0;
                  if (!step) return;
                  event.preventDefault();
                  change({
                    chat: Math.min(
                      MAX_CHAT,
                      Math.max(MIN_CHAT, layout.chat + step),
                    ),
                  });
                }}
              />
              <Preview
                project={project}
                settings={settings.data}
                notes={notes}
                onNote={(note) => {
                  setNotes((now) => [...now, note]);
                  // On large screens it appears next to the site.
                  if (window.innerWidth < 1024)
                    toast.success("Note added to your message.");
                }}
                onFiles={(files) => composer.current?.add(files)}
                onClose={() => {
                  setExpanded(false);
                  setTab("chat");
                  change({ preview: false });
                }}
                expanded={expanded}
                onExpand={setExpanded}
                handle={preview}
                className={cn(
                  "flex-1",
                  tab === "chat" && "max-lg:hidden",
                  // The frame would swallow the pointer while the split moves.
                  dragging && "pointer-events-none",
                )}
              />
            </>
          )}
        </div>
      </div>
    </div>
  );
}

function ChatCrumbs({ project, id }: { project: Project; id?: number }) {
  const chat = useChat(project, id);
  const title = id === undefined ? undefined : chat.data?.chat.title;
  return (
    <Breadcrumbs
      path={project.full_path}
      trail={[
        id === undefined
          ? { label: "AI chat" }
          : { label: "AI chat", href: chatLink(project) },
        ...(id === undefined ? [] : [{ label: title ?? "#" + String(id) }]),
      ]}
      title={title ? [title, "AI chat"] : ["AI chat"]}
    />
  );
}

/** One conversation and its composer. */
function ChatPane({
  project,
  id,
  composer,
  preview,
  notes,
  onNotes,
  onSent,
  className,
  style,
}: {
  project: Project;
  id?: number;
  composer: RefObject<ComposerHandle | null>;
  preview: RefObject<PreviewHandle | null>;
  notes: PageNote[];
  onNotes: (notes: PageNote[]) => void;
  onSent: (chat: number) => void;
  className?: string;
  style?: CSSProperties;
}) {
  const chat = useChat(project, id);
  const settings = useAiSettings(project);
  const canChat = settings.data?.can_chat ?? false;
  const options = useChatOptions(project, canChat);
  const [live, setLive] = useState<{ task: number; tokens: number }>();
  const title = chat.data?.chat.title;
  const turns = chat.data?.turns ?? [];
  const active = chat.data && activeTurn(chat.data);
  const known = chatContext(turns);
  const context =
    active && live?.task === active.task.id
      ? { ...known, tokens: live.tokens }
      : known;
  const onContext = useCallback((task: number, tokens: number) => {
    setLive({ task, tokens });
  }, []);
  // A deployment that finishes while the page is open changed the site.
  const deployed = chat.data ? deployedJobs(turns).join() : undefined;
  const seen = useRef<string>(undefined);
  useEffect(() => {
    if (deployed === undefined) return;
    const before = seen.current;
    seen.current = deployed;
    if (before === undefined || deployed.length <= before.length) return;
    if (preview.current) {
      preview.current.reload();
      toast.success("Deployed. The preview shows the new version.");
    } else toast.success("Deployed.");
  }, [deployed, preview]);
  return (
    <DropZone
      label={title ?? "New chat"}
      enabled={canChat}
      onFiles={(files) => composer.current?.add(files)}
      className={className}
      style={style}
    >
      {id !== undefined && chat.isPending ? (
        <Scroller>
          <Loading />
        </Scroller>
      ) : id !== undefined && chat.isError ? (
        <Scroller>
          {isNotFound(chat.error) ? (
            <NotFound
              what="chat"
              back={{ href: chatLink(project), label: "Start a new chat" }}
            />
          ) : (
            <Retry error={chat.error} refetch={chat.refetch} />
          )}
        </Scroller>
      ) : turns.length > 0 ? (
        <Conversation
          project={project}
          turns={turns}
          truncated={chat.data?.truncated ?? false}
          canChat={canChat}
          refresh={() => void chat.refresh()}
          onContext={onContext}
          onEdit={(text) => composer.current?.fill(text)}
        />
      ) : (
        <Scroller>
          <Welcome project={project} />
        </Scroller>
      )}
      <div className={cn(COLUMN, "grid shrink-0 gap-3 px-3 pt-2 pb-3 sm:px-4")}>
        <Availability project={project} />
        {settings.data?.available && !canChat && (
          <Note>
            {settings.data.kinds.includes("chat")
              ? "You can read this project’s chats. Only people who can push to " +
                project.default_branch +
                " can write in them."
              : "AI chat is turned off for this project. A Maintainer can allow it in Settings → AI."}
            {!settings.data.kinds.includes("chat") &&
              canConfigureAi(project) && (
                <>
                  {" "}
                  <Link
                    href={aiSettingsLink(project)}
                    className="font-medium text-accent hover:underline"
                  >
                    Open the AI settings
                  </Link>
                </>
              )}
          </Note>
        )}
        {options.data?.runner_online === false && (
          <Note warn>
            No agent runner is taking this project’s messages right now, so they
            wait. An administrator can check the runner and its tag in Admin →
            AI.
          </Note>
        )}
        {canChat && (id === undefined || chat.isSuccess) && (
          <Composer
            handle={composer}
            project={project}
            chat={id}
            task={active?.task}
            last={turns.at(-1)}
            options={options.data}
            context={context}
            deployDefault={settings.data?.deploy_default ?? false}
            notes={notes}
            onNotes={onNotes}
            onSent={onSent}
          />
        )}
      </div>
    </DropZone>
  );
}

function Note({ children, warn }: { children: ReactNode; warn?: boolean }) {
  return (
    <p
      role={warn ? "status" : "note"}
      className={cn(
        "rounded-lg border p-3 text-sm",
        warn
          ? "border-amber-600/30 bg-amber-50 text-amber-900 dark:bg-amber-400/10 dark:text-amber-100"
          : "border-line bg-panel text-muted",
      )}
    >
      {children}
    </p>
  );
}

/** The conversation's area; files dropped anywhere on it are attached. */
function DropZone({
  label,
  enabled,
  onFiles,
  children,
  className,
  style,
}: {
  label: string;
  enabled: boolean;
  onFiles: (files: File[]) => void;
  children: ReactNode;
  className?: string;
  style?: CSSProperties;
}) {
  const [over, setOver] = useState(false);
  const carries = (event: DragEvent) =>
    enabled && event.dataTransfer.types.includes("Files");
  return (
    <section
      aria-label={label}
      style={style}
      className={cn("relative flex min-h-0 min-w-0 flex-1 flex-col", className)}
      onDragOver={(event) => {
        if (!carries(event)) return;
        event.preventDefault();
        setOver(true);
      }}
      onDragLeave={(event) => {
        if (
          !(event.relatedTarget instanceof Node) ||
          !event.currentTarget.contains(event.relatedTarget)
        )
          setOver(false);
      }}
      onDrop={(event) => {
        if (!carries(event)) return;
        event.preventDefault();
        setOver(false);
        onFiles([...event.dataTransfer.files]);
      }}
    >
      {children}
      {over && (
        <div className="pointer-events-none absolute inset-2 z-10 flex items-center justify-center gap-2 rounded-2xl border-2 border-dashed border-accent bg-panel/90 text-lg font-medium">
          <Upload aria-hidden />
          Drop files to attach them
        </div>
      )}
    </section>
  );
}

/**
 * Scrolls its content and follows it while the reader is at the end, so new
 * steps stay in view; reading further up is never interrupted.
 */
function Scroller({ children }: { children: ReactNode }) {
  const view = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const follow = useRef(true);
  const [away, setAway] = useState(false);
  const toEnd = () => {
    view.current?.scrollTo({ top: view.current.scrollHeight });
  };
  useEffect(() => {
    toEnd();
    const inner = content.current;
    if (!inner || typeof ResizeObserver === "undefined") return;
    const watch = new ResizeObserver(() => {
      if (follow.current) toEnd();
    });
    watch.observe(inner);
    return () => {
      watch.disconnect();
    };
  }, []);
  return (
    <div className="relative min-h-0 flex-1">
      <div
        ref={view}
        // Scrollable by keyboard.
        tabIndex={0}
        role="region"
        aria-label="Conversation"
        className="h-full overflow-y-auto overscroll-contain outline-none focus-visible:ring-2 focus-visible:ring-accent/40"
        onScroll={(event) => {
          const box = event.currentTarget;
          const end = box.scrollHeight - box.scrollTop - box.clientHeight < 80;
          follow.current = end;
          setAway(!end);
        }}
      >
        <div
          ref={content}
          className={cn(COLUMN, "grid min-h-full px-3 py-6 sm:px-4")}
        >
          {children}
        </div>
      </div>
      {away && (
        <Button
          type="button"
          variant="outline"
          className="absolute bottom-3 left-1/2 h-9 -translate-x-1/2 rounded-full px-3 shadow-md"
          onClick={() => {
            follow.current = true;
            toEnd();
          }}
        >
          <ArrowDown />
          Newest
        </Button>
      )}
    </div>
  );
}

function Welcome({ project }: { project: Project }) {
  return (
    <div className="grid content-center justify-items-center gap-3 py-6 text-center">
      <SquareTerminal className="text-accent" size={32} aria-hidden />
      <h1 className="text-2xl font-semibold tracking-tight">
        What should change in {project.name}?
      </h1>
      <p className="max-w-xl text-muted">
        Claude Code edits the code, tests it where it can, and commits to{" "}
        <code>{project.default_branch}</code> as you. Below you choose whether
        your pipeline also deploys it. Nobody reviews the change first. Open the
        site preview to point at what should change, or ask questions about the
        code, which changes nothing.
      </p>
    </div>
  );
}

function Conversation({
  project,
  turns,
  truncated,
  canChat,
  refresh,
  onContext,
  onEdit,
}: {
  project: Project;
  turns: ChatTurn[];
  truncated: boolean;
  canChat: boolean;
  refresh: () => void;
  onContext: (task: number, tokens: number) => void;
  onEdit: (text: string) => void;
}) {
  const newest = turns.at(-1);
  return (
    // A new message always brings the reader back to the end.
    <Scroller key={newest?.task.id}>
      <div className="grid min-w-0 content-start gap-10">
        {truncated && (
          <p className="text-center text-sm text-muted">
            Only the newest {turns.length} messages are shown.
          </p>
        )}
        <ol aria-label="Messages" className="grid min-w-0 gap-10">
          {turns.map((turn) => (
            <Turn
              key={turn.task.id}
              project={project}
              turn={turn}
              newest={turn === newest}
              canChat={canChat}
              refresh={refresh}
              onContext={onContext}
              onEdit={onEdit}
            />
          ))}
        </ol>
      </div>
    </Scroller>
  );
}

function Turn({
  project,
  turn,
  newest,
  canChat,
  refresh,
  onContext,
  onEdit,
}: {
  project: Project;
  turn: ChatTurn;
  newest: boolean;
  canChat: boolean;
  refresh: () => void;
  onContext: (task: number, tokens: number) => void;
  onEdit: (text: string) => void;
}) {
  const { task } = turn;
  const action = useTaskAction(project);
  return (
    <li className="group/turn grid min-w-0 gap-4">
      {task.instructions ? (
        <div className="flex min-w-0 max-w-[92%] gap-3 justify-self-end">
          <div className="grid min-w-0 justify-items-end gap-2">
            {turn.attachments.length > 0 && <Attached turn={turn} />}
            {turn.page_notes.length > 0 && (
              <SentNotes notes={turn.page_notes} />
            )}
            <div className="min-w-0 rounded-2xl rounded-tr-sm bg-indigo-50 px-4 py-2.5 whitespace-pre-wrap wrap-anywhere dark:bg-indigo-400/15">
              <span className="sr-only">
                {task.requested_by.name || task.requested_by.username}{" "}
                wrote:{" "}
              </span>
              {task.instructions}
            </div>
            <div className="-mt-1 flex gap-1 pointer-fine:opacity-0 pointer-fine:group-hover/turn:opacity-100 pointer-fine:focus-within:opacity-100">
              <CopyText text={task.instructions} what="message" />
              {canChat && (
                <SmallAction
                  label="Edit and send again"
                  icon={Pencil}
                  onClick={() => {
                    onEdit(task.instructions ?? "");
                  }}
                />
              )}
            </div>
          </div>
          <UserAvatar
            user={task.requested_by.username ? task.requested_by : null}
            size={24}
          />
        </div>
      ) : (
        <p className="flex items-center gap-2 text-sm text-muted">
          <Wrench size={15} aria-hidden />
          The pipeline failed. Automatic fix {turn.fix_attempt} of {MAX_FIXES}.
        </p>
      )}
      <div className="grid min-w-0 gap-4" aria-live="polite">
        <Activity project={project} turn={turn} onContext={onContext} />
        {turn.reply_html && <Reply html={turn.reply_html} />}
        {(task.status === "failed" || task.status === "canceled") && (
          <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-2 text-sm">
            <AiStatusBadge status={task.status} />
            <span className="min-w-0 wrap-anywhere">
              {task.status === "canceled"
                ? "Stopped. Nothing was committed."
                : (task.error ?? "The AI could not finish.")}
            </span>
            <Link
              href={taskLink(project, task.id)}
              className="text-accent hover:underline"
            >
              Full log
            </Link>
            {newest && canChat && (
              <Button
                type="button"
                variant="outline"
                className="h-8 px-3"
                pending={action.isPending}
                onClick={() => {
                  action.mutate(
                    { task, action: "retry" },
                    { onSuccess: refresh },
                  );
                }}
              >
                <RotateCw />
                Try again
              </Button>
            )}
          </div>
        )}
        {turn.commit_sha && (
          <Shipped
            project={project}
            sha={turn.commit_sha}
            title={turn.commit_title ?? ""}
            pipeline={turn.pipeline ?? undefined}
            deploy={turn.deploy}
            exhausted={newest && turn.fix_attempt >= MAX_FIXES}
            refresh={refresh}
          />
        )}
        <Facts turn={turn} />
      </div>
    </li>
  );
}

function SmallAction({
  label,
  icon: Icon,
  onClick,
}: {
  label: string;
  icon: LucideIcon;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className="flex size-8 cursor-pointer items-center justify-center rounded-md text-muted hover:bg-zinc-100 hover:text-accent dark:hover:bg-zinc-800"
      onClick={onClick}
    >
      <Icon size={15} aria-hidden />
    </button>
  );
}

function CopyText({
  text,
  what,
}: {
  text: string | (() => string);
  what: string;
}) {
  return (
    <SmallAction
      label={"Copy " + what}
      icon={Copy}
      onClick={() => {
        navigator.clipboard
          .writeText(typeof text === "string" ? text : text())
          .then(
            () => toast.success("Copied."),
            () => toast.error("Select the text and copy it manually."),
          );
      }}
    />
  );
}

function Reply({ html }: { html: string }) {
  const body = useRef<HTMLDivElement>(null);
  return (
    <div className="grid min-w-0 gap-1">
      <div ref={body} className="min-w-0">
        <RenderedMarkdown html={html} />
      </div>
      <div className="flex pointer-fine:opacity-0 pointer-fine:group-hover/turn:opacity-100 pointer-fine:focus-within:opacity-100">
        <CopyText text={() => body.current?.innerText ?? ""} what="answer" />
      </div>
    </div>
  );
}

/** The notes on the site a message carried. */
function SentNotes({ notes }: { notes: PageNote[] }) {
  return (
    <ul
      aria-label="Notes on the site"
      className="grid max-w-full min-w-0 gap-1 text-sm"
    >
      {notes.map((note, i) => (
        <li
          key={i}
          className="flex min-w-0 items-start gap-2 rounded-lg border border-line bg-panel px-2.5 py-1.5"
        >
          <Pin number={i + 1} />
          <span className="grid min-w-0">
            <span className="wrap-anywhere">{note.note}</span>
            <code className="truncate text-xs text-muted" title={note.selector}>
              {note.path} · {note.label}
            </code>
          </span>
        </li>
      ))}
    </ul>
  );
}

function Attached({ turn }: { turn: ChatTurn }) {
  return (
    <ul
      aria-label="Attached files"
      className="flex min-w-0 flex-wrap justify-end gap-2"
    >
      {turn.attachments.map((file) => (
        <li key={file.url} className="min-w-0">
          <a
            href={file.url}
            target="_blank"
            rel="noreferrer"
            title={"Open " + file.name}
            className="block rounded-lg hover:opacity-85"
          >
            {file.image ? (
              // eslint-disable-next-line @next/next/no-img-element -- a same-origin upload behind the session
              <img
                src={file.url}
                alt={file.name}
                className="max-h-48 min-h-12 max-w-full min-w-12 rounded-lg border border-line bg-panel object-contain"
              />
            ) : (
              <FileChip name={file.name} />
            )}
          </a>
        </li>
      ))}
    </ul>
  );
}

/** Which model answered, how long it took and what it cost. */
function Facts({ turn }: { turn: ChatTurn }) {
  if (isActiveTask(turn.task)) return null;
  const facts = [
    turn.model_used && modelName(turn.model_used),
    turn.effort && effortLabel(turn.effort) + " effort",
    taskDuration(turn.task),
    formatCost(turn.task.cost_usd),
  ].filter(Boolean);
  return facts.length > 0 ? (
    <p className="text-xs text-muted">{facts.join(" · ")}</p>
  ) : null;
}

/** Seconds since `since`, ticking. */
function Elapsed({ since }: { since: string }) {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => {
      setNow(Date.now());
    }, 1000);
    return () => {
      clearInterval(timer);
    };
  }, []);
  const seconds = Math.max(0, Math.round((now - Date.parse(since)) / 1000));
  return (
    // Not announced every second.
    <span aria-live="off" className="tabular-nums">
      {seconds >= 60 && String(Math.floor(seconds / 60)) + "m "}
      {seconds % 60}s
    </span>
  );
}

/** What the agent does: open while it works, folded afterwards. */
function Activity({
  project,
  turn,
  onContext,
}: {
  project: Project;
  turn: ChatTurn;
  onContext: (task: number, tokens: number) => void;
}) {
  const { task } = turn;
  const [open, setOpen] = useState(false);
  if (isActiveTask(task))
    return (
      <div className="grid min-w-0 gap-3">
        <p className="flex items-center gap-2 text-sm font-medium">
          <Spinner size="sm" />
          {task.status === "queued" ? (
            "Waiting for the agent runner…"
          ) : (
            <>
              Working…
              {task.started_at && (
                <span className="font-normal text-muted">
                  <Elapsed since={task.started_at} />
                </span>
              )}
            </>
          )}
        </p>
        <Steps project={project} turn={turn} limit={12} onContext={onContext} />
      </div>
    );
  return (
    <details
      className="group min-w-0"
      onToggle={(event) => {
        setOpen(event.currentTarget.open);
      }}
    >
      <summary className="flex w-fit cursor-pointer list-none items-center gap-1 text-sm text-muted hover:text-accent">
        <ChevronRight
          size={15}
          aria-hidden
          className="transition-transform group-open:rotate-90 motion-reduce:transition-none"
        />
        What the AI did
      </summary>
      {open && (
        <div className="mt-3">
          <Steps project={project} turn={turn} />
        </div>
      )}
    </details>
  );
}

function Steps({
  project,
  turn,
  limit,
  onContext,
}: {
  project: Project;
  turn: ChatTurn;
  /** Show only the newest steps. */
  limit?: number;
  onContext?: (task: number, tokens: number) => void;
}) {
  const log = useTaskLog(project, turn.task);
  const lines = log.model.all;
  const steps = agentSteps(lines);
  const shown = limit ? steps.slice(-limit) : steps;
  const tokens = liveContext(lines);
  const task = turn.task.id;
  useEffect(() => {
    if (tokens !== undefined) onContext?.(task, tokens);
  }, [task, tokens, onContext]);
  if (!log.loaded) return limit ? null : <Loading />;
  if (log.error !== undefined)
    return <p className="text-sm text-muted">The steps couldn’t be loaded.</p>;
  if (steps.length === 0)
    return limit ? null : (
      <p className="text-sm text-muted">
        No steps were recorded.{" "}
        <Link
          href={taskLink(project, task)}
          className="text-accent hover:underline"
        >
          Full log
        </Link>
      </p>
    );
  return (
    <ul aria-label="Steps" className="grid min-w-0 gap-1.5 text-sm">
      {steps.length > shown.length && (
        <li className="pl-6 text-muted">
          {steps.length - shown.length} earlier steps
        </li>
      )}
      {shown.map((step) => (
        <StepRow key={step.line} step={step} />
      ))}
    </ul>
  );
}

const TOOL_ICON: Record<string, LucideIcon> = {
  Bash: SquareTerminal,
  Read: FileText,
  Edit: FilePenLine,
  MultiEdit: FilePenLine,
  Write: FilePenLine,
  Grep: Search,
  Glob: Search,
  LS: Search,
};

function StepRow({ step }: { step: Step }) {
  if (step.kind === "text")
    return (
      <li className="pl-6 whitespace-pre-wrap wrap-anywhere">{step.text}</li>
    );
  const Icon = TOOL_ICON[step.tool] ?? Wrench;
  return (
    <li className="flex min-w-0 items-center gap-2 text-muted">
      <Icon size={16} aria-hidden className="shrink-0" />
      <span className="shrink-0">{toolLabel(step.tool)}</span>
      {step.detail && (
        <code
          title={step.detail}
          className="min-w-0 truncate rounded bg-zinc-100 px-1.5 font-mono text-[13px] leading-6 dark:bg-zinc-800"
        >
          {step.detail}
        </code>
      )}
    </li>
  );
}

/** The commit on the default branch, its pipeline, and the jobs left to a person. */
function Shipped({
  project,
  sha,
  title,
  pipeline,
  deploy,
  exhausted,
  refresh,
}: {
  project: Project;
  sha: string;
  title: string;
  pipeline?: ChatPipeline;
  /** The member chose to deploy. */
  deploy: boolean;
  exhausted: boolean;
  refresh: () => void;
}) {
  const listed =
    pipeline?.jobs.filter((job) => job.manual || job.deploys) ?? [];
  const deployments = pipeline?.jobs.filter((job) => job.deploys) ?? [];
  // A rollback keeps waiting after a deployment has started.
  const waits =
    deployments.some((job) => job.status === "manual") &&
    deployments.every((job) =>
      ["manual", "created", "skipped"].includes(job.status),
    );
  const failed = pipeline?.jobs.some((job) => job.status === "failed") ?? false;
  return (
    <Panel className="grid min-w-0 gap-3 p-4 text-sm sm:p-4">
      <p className="flex min-w-0 items-center gap-2">
        <GitCommitHorizontal size={16} aria-hidden className="shrink-0" />
        <span className="shrink-0">
          Committed to <code>{project.default_branch}</code>
        </span>
        <Link
          href={link(project, "commit", sha)}
          title={title}
          className="min-w-0 truncate font-medium text-accent hover:underline"
        >
          <code className="font-mono">{sha.slice(0, 8)}</code> {title}
        </Link>
      </p>
      {pipeline ? (
        <p className="flex min-w-0 items-center gap-2">
          <StatusIcon kind={statusKind(pipeline.status)} />
          <span className="min-w-0 wrap-anywhere">
            <Link
              href={pipelineLink(project, pipeline.id)}
              className="font-medium text-accent hover:underline"
            >
              Pipeline #{pipeline.id}
            </Link>{" "}
            {pipelineSummary(pipeline)}
          </span>
        </p>
      ) : (
        <p className="text-muted">No pipeline has started for this commit.</p>
      )}
      {deploy && pipeline && deployments.length === 0 && (
        <p className="text-muted">
          This pipeline has no deploy job BGit knows, so nothing was deployed. A
          Maintainer can name the job in{" "}
          <Link
            href={aiSettingsLink(project)}
            className="text-accent hover:underline"
          >
            Settings → AI
          </Link>
          .
        </p>
      )}
      {waits && !isActive(pipeline?.status ?? "") && (
        <p>
          {deploy
            ? "Not deployed by BGit: something newer is on " +
              project.default_branch +
              ", or it isn’t clear which job deploys to production."
            : "Committed only. Start the deployment when you are ready."}
        </p>
      )}
      {exhausted && failed && (
        <p role="status" className="text-red-700 dark:text-red-300">
          {MAX_FIXES} automatic fixes didn’t repair the pipeline. Look at the
          failed job, then tell the AI what to try.
        </p>
      )}
      {listed.length > 0 && (
        <div className="grid min-w-0 gap-1">
          <h3 className="font-semibold">
            {deployments.length > 0
              ? listed.length > deployments.length
                ? "Deployment and manual jobs"
                : "Deployment"
              : "Manual jobs"}
          </h3>
          <ul className="grid min-w-0 divide-y divide-line">
            {listed.map((job) => (
              <ManualJob
                key={job.id}
                project={project}
                job={job}
                refresh={refresh}
              />
            ))}
          </ul>
        </div>
      )}
    </Panel>
  );
}

function ManualJob({
  project,
  job,
  refresh,
}: {
  project: Project;
  job: ChatJob;
  refresh: () => void;
}) {
  const run = useJobAction(project);
  const kind = statusKind(job.status);
  const action =
    job.status === "manual"
      ? "play"
      : job.status === "failed" || job.status === "canceled"
        ? "retry"
        : undefined;
  return (
    <li className="flex min-h-11 min-w-0 items-center gap-2 py-1">
      <StatusIcon kind={kind} label={STATUSES[kind].label} />
      <Link
        href={jobLink(project, job.id)}
        className="min-w-0 truncate font-medium hover:underline"
      >
        {job.name}
      </Link>
      <span className="truncate text-muted">{job.stage}</span>
      {action && ciPermissions(project).run && (
        <Button
          type="button"
          variant="outline"
          className="ml-auto h-8 shrink-0 px-3"
          aria-label={(action === "play" ? "Run " : "Retry ") + job.name}
          pending={run.isPending}
          onClick={() => {
            run.mutate({ job, action }, { onSettled: refresh });
          }}
        >
          {action === "play" ? <Play /> : <RotateCw />}
          {action === "play" ? "Run" : "Retry"}
        </Button>
      )}
    </li>
  );
}
