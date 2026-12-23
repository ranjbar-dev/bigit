"use client";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type DragEvent,
  type ReactNode,
} from "react";
import Link from "next/link";
import {
  ArrowDown,
  ChevronRight,
  FilePenLine,
  FileText,
  GitCommitHorizontal,
  MessagesSquare,
  MessageSquarePlus,
  Play,
  RotateCw,
  Search,
  SquareTerminal,
  Upload,
  Wrench,
  type LucideIcon,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Loading, Spinner } from "@/components/ui/spinner";
import { UserAvatar } from "@/features/shared/avatar";
import { Panel, Retry } from "@/features/shared/form";
import { Breadcrumbs, NotFound, TimeAgo } from "@/features/issues/components";
import { isNotFound, type Project } from "@/features/issues/model";
import { RenderedMarkdown } from "@/features/markdown/rendered";
import { link } from "@/features/repository/model";
import { useJobAction } from "@/features/ci/api";
import {
  ciPermissions,
  jobLink,
  pipelineLink,
  statusKind,
  STATUSES,
} from "@/features/ci/model";
import { StatusIcon } from "@/features/ci/status";
import { cn } from "@/lib/utils";
import { useAiSettings, useTaskAction, useTaskLog } from "./api";
import { useChat, useChatOptions, useChats } from "./chat-api";
import { Composer, FileChip, type ComposerHandle } from "./chat-composer";
import {
  activeTurn,
  agentSteps,
  chatContext,
  chatGroups,
  chatLink,
  effortLabel,
  liveContext,
  MAX_FIXES,
  modelName,
  pipelineSummary,
  toolLabel,
  type Chat,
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
import { Availability } from "./tasks";

/** The page fills the window below the header; the conversation scrolls inside it. */
const FRAME =
  "-my-4 flex h-[calc(100dvh-var(--shell-top))] min-h-[30rem] min-w-0 flex-col sm:-my-8 lg:-my-10";
const COLUMN = "mx-auto w-full max-w-3xl min-w-0";

/** `/-/ai/chat[/<id>]`: talk to the AI, which commits to the default branch. */
export function AiChatPage({ project, id }: { project: Project; id?: number }) {
  const chat = useChat(project, id);
  const settings = useAiSettings(project);
  const canChat = settings.data?.can_chat ?? false;
  const options = useChatOptions(project, canChat);
  const composer = useRef<ComposerHandle>(null);
  const [listOpen, setListOpen] = useState(false);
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
  return (
    <div className={FRAME}>
      <div className="flex min-h-14 shrink-0 items-center gap-3 border-b border-line py-2">
        <div className="min-w-0 flex-1">
          <Breadcrumbs
            path={project.full_path}
            trail={[
              id === undefined
                ? { label: "AI chat" }
                : { label: "AI chat", href: chatLink(project) },
              ...(id === undefined
                ? []
                : [{ label: title ?? "#" + String(id) }]),
            ]}
            title={title ? [title, "AI chat"] : ["AI chat"]}
          />
        </div>
        <Button
          type="button"
          variant="outline"
          className="h-9 shrink-0 px-3 lg:hidden"
          aria-expanded={listOpen}
          onClick={() => {
            setListOpen((open) => !open);
          }}
        >
          <MessagesSquare />
          Chats
        </Button>
      </div>
      <div className="flex min-h-0 flex-1 flex-col lg:flex-row">
        <ChatList
          project={project}
          current={id}
          canChat={canChat}
          className={cn(
            "max-h-[45dvh] shrink-0 border-b border-line lg:block lg:max-h-none lg:w-64 lg:border-r lg:border-b-0",
            !listOpen && "hidden",
          )}
        />
        <DropZone
          label={title ?? "New chat"}
          enabled={canChat}
          onFiles={(files) => composer.current?.add(files)}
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
            />
          ) : (
            <Scroller>
              <Welcome project={project} />
            </Scroller>
          )}
          <div className={cn(COLUMN, "grid shrink-0 gap-3 px-1 pt-2 pb-4")}>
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
                No agent runner is taking this project’s messages right now, so
                they wait. An administrator can check the runner and its tag in
                Admin → AI.
              </Note>
            )}
            {canChat && (id === undefined || chat.isSuccess) && (
              <Composer
                key={id ?? 0}
                handle={composer}
                project={project}
                chat={id}
                task={active?.task}
                last={turns.at(-1)}
                options={options.data}
                context={context}
              />
            )}
          </div>
        </DropZone>
      </div>
    </div>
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
}: {
  label: string;
  enabled: boolean;
  onFiles: (files: File[]) => void;
  children: ReactNode;
}) {
  const [over, setOver] = useState(false);
  const carries = (event: DragEvent) =>
    enabled && event.dataTransfer.types.includes("Files");
  return (
    <section
      aria-label={label}
      className="relative flex min-h-0 min-w-0 flex-1 flex-col lg:pl-6"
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
        <div ref={content} className={cn(COLUMN, "grid min-h-full px-1 py-6")}>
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

function ChatList({
  project,
  current,
  canChat,
  className,
}: {
  project: Project;
  current?: number;
  canChat: boolean;
  className?: string;
}) {
  const chats = useChats(project);
  return (
    <nav
      aria-label="Chats"
      className={cn("min-w-0 overflow-y-auto py-4 lg:pr-4", className)}
    >
      {canChat && (
        <Button
          asChild
          variant="outline"
          className="mb-4 w-full justify-start px-3"
        >
          <Link
            href={chatLink(project)}
            aria-current={current === undefined ? "page" : undefined}
          >
            <MessageSquarePlus />
            New chat
          </Link>
        </Button>
      )}
      {chats.isPending ? (
        <Loading />
      ) : chats.isError ? (
        <Retry error={chats.error} refetch={chats.refetch} />
      ) : chats.items.length === 0 ? (
        <p className="px-2 text-sm text-muted">No chats yet.</p>
      ) : (
        <div className="grid gap-4">
          {chatGroups(chats.items).map((group) => (
            <section key={group.label} aria-label={group.label}>
              <h2 className="px-2 pb-1 text-xs font-medium text-muted">
                {group.label}
              </h2>
              <ul className="grid gap-0.5">
                {group.chats.map((chat) => (
                  <ChatRow
                    key={chat.id}
                    project={project}
                    chat={chat}
                    current={chat.id === current}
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
    </nav>
  );
}

function ChatRow({
  project,
  chat,
  current,
}: {
  project: Project;
  chat: Chat;
  current: boolean;
}) {
  return (
    <li>
      <Link
        href={chatLink(project, chat.id)}
        aria-current={current ? "page" : undefined}
        className={cn(
          "grid min-w-0 gap-0.5 rounded-lg px-2 py-1.5 hover:bg-zinc-100 dark:hover:bg-zinc-800",
          current && "bg-indigo-50 dark:bg-indigo-400/15",
        )}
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
    </li>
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
        <code>{project.default_branch}</code> as you. Your pipeline then builds
        and deploys it. Nobody reviews the change first. You can also ask
        questions about the code, which changes nothing.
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
}: {
  project: Project;
  turns: ChatTurn[];
  truncated: boolean;
  canChat: boolean;
  refresh: () => void;
  onContext: (task: number, tokens: number) => void;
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
}: {
  project: Project;
  turn: ChatTurn;
  newest: boolean;
  canChat: boolean;
  refresh: () => void;
  onContext: (task: number, tokens: number) => void;
}) {
  const { task } = turn;
  const action = useTaskAction(project);
  return (
    <li className="grid min-w-0 gap-4">
      {task.instructions ? (
        <div className="flex min-w-0 max-w-[85%] gap-3 justify-self-end">
          <div className="grid min-w-0 justify-items-end gap-2">
            {turn.attachments.length > 0 && <Attached turn={turn} />}
            <div className="min-w-0 rounded-2xl rounded-tr-sm bg-indigo-50 px-4 py-2.5 whitespace-pre-wrap wrap-anywhere dark:bg-indigo-400/15">
              <span className="sr-only">
                {task.requested_by.name || task.requested_by.username}{" "}
                wrote:{" "}
              </span>
              {task.instructions}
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
        {turn.reply_html && <RenderedMarkdown html={turn.reply_html} />}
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
            exhausted={newest && turn.fix_attempt >= MAX_FIXES}
            refresh={refresh}
          />
        )}
        <Facts turn={turn} />
      </div>
    </li>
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
  exhausted,
  refresh,
}: {
  project: Project;
  sha: string;
  title: string;
  pipeline?: ChatPipeline;
  exhausted: boolean;
  refresh: () => void;
}) {
  const manual = pipeline?.jobs.filter((job) => job.manual) ?? [];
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
      {exhausted && failed && (
        <p role="status" className="text-red-700 dark:text-red-300">
          {MAX_FIXES} automatic fixes didn’t repair the pipeline. Look at the
          failed job, then tell the AI what to try.
        </p>
      )}
      {manual.length > 0 && (
        <div className="grid min-w-0 gap-1">
          <h3 className="font-semibold">Manual jobs</h3>
          <ul className="grid min-w-0 divide-y divide-line">
            {manual.map((job) => (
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
