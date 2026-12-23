"use client";
import {
  useEffect,
  useId,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import Link from "next/link";
import { useRouter } from "next/navigation";
import {
  ArrowUp,
  ChevronRight,
  GitCommitHorizontal,
  MessageSquarePlus,
  Play,
  RotateCw,
  Square,
  TerminalSquare,
  Wrench,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/input";
import { Loading, Spinner } from "@/components/ui/spinner";
import { UserAvatar } from "@/features/shared/avatar";
import { Panel, Retry } from "@/features/shared/form";
import { useHydrated } from "@/features/shared/hydrated";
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
import { useChat, useChats, useSendMessage } from "./chat-api";
import {
  activeTurn,
  agentSteps,
  chatLink,
  MAX_FIXES,
  messageTooLong,
  pipelineSummary,
  toolLabel,
  type Chat,
  type ChatJob,
  type ChatPipeline,
  type ChatTurn,
  type Step,
} from "./chat-model";
import { AiStatusBadge } from "./components";
import { aiStatus, backendLabel, isActiveTask, taskLink } from "./model";
import { Availability } from "./tasks";

/** `/-/ai/chat[/<id>]`: talk to the AI, which commits to the default branch. */
export function AiChatPage({ project, id }: { project: Project; id?: number }) {
  const chat = useChat(project, id);
  const settings = useAiSettings(project);
  const canChat = settings.data?.can_chat ?? false;
  const title = chat.data?.chat.title;
  const working = !!chat.data && !!activeTurn(chat.data);
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-5">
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
      <div className="grid min-w-0 gap-6 lg:grid-cols-[15rem_minmax(0,1fr)]">
        <ChatList project={project} current={id} canChat={canChat} />
        <section
          aria-label={title ?? "New chat"}
          className="order-first flex min-h-[calc(100dvh-12rem)] min-w-0 flex-col gap-5 lg:order-none"
        >
          {id === undefined ? (
            <Welcome project={project} />
          ) : chat.isPending ? (
            <Loading />
          ) : chat.isError ? (
            isNotFound(chat.error) ? (
              <NotFound
                what="chat"
                back={{ href: chatLink(project), label: "Start a new chat" }}
              />
            ) : (
              <Retry error={chat.error} refetch={chat.refetch} />
            )
          ) : (
            <Conversation
              project={project}
              turns={chat.data.turns}
              truncated={chat.data.truncated}
              canChat={canChat}
              refresh={() => void chat.refresh()}
            />
          )}
          <Availability project={project} />
          {settings.data?.available && !canChat && (
            <p
              role="note"
              className="rounded-lg border border-line bg-panel p-3 text-sm text-muted"
            >
              {settings.data.kinds.includes("chat")
                ? "You can read this project’s chats. Only people who can push to " +
                  project.default_branch +
                  " can write in them."
                : "AI chat is turned off for this project. A Maintainer can allow it in Settings → AI."}
            </p>
          )}
          {canChat && (id === undefined || chat.isSuccess) && (
            <Composer
              key={id ?? 0}
              project={project}
              chat={id}
              working={working}
              task={chat.data && activeTurn(chat.data)?.task}
              backends={settings.data?.backends ?? []}
              backend={
                chat.data?.turns.at(-1)?.task.backend ??
                settings.data?.effective_backend
              }
            />
          )}
        </section>
      </div>
    </div>
  );
}

function ChatList({
  project,
  current,
  canChat,
}: {
  project: Project;
  current?: number;
  canChat: boolean;
}) {
  const chats = useChats(project);
  return (
    <nav aria-label="Chats" className="grid min-w-0 content-start gap-2">
      {canChat && (
        <Button asChild variant="outline" className="justify-start">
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
        <ul className="grid gap-0.5">
          {chats.items.map((chat) => (
            <ChatRow
              key={chat.id}
              project={project}
              chat={chat}
              current={chat.id === current}
            />
          ))}
        </ul>
      )}
      {chats.hasNextPage && (
        <Button
          type="button"
          variant="ghost"
          pending={chats.isFetchingNextPage}
          onClick={() => void chats.fetchNextPage()}
        >
          Older chats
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
          current && "bg-zinc-100 dark:bg-zinc-800",
        )}
      >
        <span className="flex min-w-0 items-center gap-2 text-sm font-medium">
          <span className="truncate">{chat.title}</span>
          {isActiveTask(chat) && (
            <StatusIcon
              kind="running"
              size={14}
              label="working"
              className="ml-auto"
            />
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
    <div className="grid flex-1 content-center justify-items-center gap-3 py-10 text-center">
      <TerminalSquare className="text-accent" size={32} aria-hidden />
      <h1 className="text-2xl font-semibold tracking-tight">
        What should change in {project.name}?
      </h1>
      <p className="max-w-xl text-muted">
        The AI edits the code, tests it where it can, and commits to{" "}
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
}: {
  project: Project;
  turns: ChatTurn[];
  truncated: boolean;
  canChat: boolean;
  refresh: () => void;
}) {
  const end = useRef<HTMLDivElement>(null);
  const newest = turns.at(-1);
  // Follow the conversation: on opening it and whenever a turn starts or is answered.
  const mark = String(newest?.task.id) + ":" + String(newest?.task.status);
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [mark]);
  return (
    <div className="grid min-w-0 flex-1 content-start gap-8">
      {truncated && (
        <p className="text-center text-sm text-muted">
          Only the newest {turns.length} messages are shown.
        </p>
      )}
      <ol aria-label="Messages" className="grid min-w-0 gap-8">
        {turns.map((turn) => (
          <Turn
            key={turn.task.id}
            project={project}
            turn={turn}
            newest={turn === newest}
            canChat={canChat}
            refresh={refresh}
          />
        ))}
      </ol>
      <div ref={end} aria-hidden className="scroll-mb-48" />
    </div>
  );
}

function Turn({
  project,
  turn,
  newest,
  canChat,
  refresh,
}: {
  project: Project;
  turn: ChatTurn;
  newest: boolean;
  canChat: boolean;
  refresh: () => void;
}) {
  const { task } = turn;
  const action = useTaskAction(project);
  return (
    <li className="grid min-w-0 gap-4">
      {task.instructions ? (
        <div className="flex min-w-0 gap-3 justify-self-end">
          <div className="min-w-0 rounded-2xl rounded-tr-sm bg-indigo-50 px-4 py-2.5 whitespace-pre-wrap wrap-anywhere dark:bg-indigo-400/15">
            <span className="sr-only">
              {task.requested_by.name || task.requested_by.username} wrote:{" "}
            </span>
            {task.instructions}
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
      <div className="grid min-w-0 gap-3" aria-live="polite">
        <Activity project={project} turn={turn} />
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
      </div>
    </li>
  );
}

/** What the agent does: open while it works, folded afterwards. */
function Activity({ project, turn }: { project: Project; turn: ChatTurn }) {
  const active = isActiveTask(turn.task);
  const [open, setOpen] = useState(false);
  if (active)
    return (
      <div className="grid min-w-0 gap-2">
        <p className="flex items-center gap-2 text-sm text-muted">
          <Spinner size="sm" />
          {turn.task.status === "queued"
            ? "Waiting for an agent runner…"
            : backendLabel(turn.task.backend) + " is working…"}
        </p>
        <Steps project={project} turn={turn} limit={12} />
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
        <div className="mt-2">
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
}: {
  project: Project;
  turn: ChatTurn;
  /** Show only the newest steps. */
  limit?: number;
}) {
  const log = useTaskLog(project, turn.task);
  const steps = agentSteps(log.model.all);
  const shown = limit ? steps.slice(-limit) : steps;
  if (!log.loaded) return limit ? null : <Loading />;
  if (log.error !== undefined)
    return <p className="text-sm text-muted">The steps couldn’t be loaded.</p>;
  if (steps.length === 0)
    return limit ? null : (
      <p className="text-sm text-muted">
        No steps were recorded.{" "}
        <Link
          href={taskLink(project, turn.task.id)}
          className="text-accent hover:underline"
        >
          Full log
        </Link>
      </p>
    );
  return (
    <ul
      aria-label="Steps"
      className="grid min-w-0 gap-1 border-l border-line pl-4 text-sm"
    >
      {steps.length > shown.length && (
        <li className="text-muted">
          {steps.length - shown.length} earlier steps
        </li>
      )}
      {shown.map((step) => (
        <StepRow key={step.line} step={step} />
      ))}
    </ul>
  );
}

function StepRow({ step }: { step: Step }) {
  if (step.kind === "text")
    return (
      <li className="whitespace-pre-wrap wrap-anywhere text-muted">
        {step.text}
      </li>
    );
  return (
    <li className="flex min-w-0 gap-2">
      <span className="shrink-0 font-medium">{toolLabel(step.tool)}</span>
      {step.detail && (
        <code
          title={step.detail}
          className="min-w-0 truncate font-mono text-[13px] leading-5 text-muted"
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

function Composer({
  project,
  chat,
  working,
  task,
  backends,
  backend,
}: {
  project: Project;
  chat?: number;
  working: boolean;
  task?: ChatTurn["task"];
  backends: string[];
  backend?: string;
}) {
  const id = useId();
  const router = useRouter();
  const hydrated = useHydrated();
  const [text, setText] = useState("");
  const [choice, setChoice] = useState<string>();
  const send = useSendMessage(project, chat);
  const stop = useTaskAction(project);
  const input = useRef<HTMLTextAreaElement>(null);
  const long = messageTooLong(text);
  const ready = hydrated && !!text.trim() && !long && !working;
  function submit() {
    if (!ready || send.isPending) return;
    send.mutate(
      { message: text.trim(), backend: choice },
      {
        onSuccess: (detail) => {
          setText("");
          if (chat === undefined)
            router.push(chatLink(project, detail.chat.id));
          else input.current?.focus();
        },
      },
    );
  }
  function key(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (
      event.key === "Enter" &&
      !event.shiftKey &&
      !event.nativeEvent.isComposing
    ) {
      event.preventDefault();
      submit();
    }
  }
  let hint: ReactNode = "Enter sends, Shift+Enter starts a new line.";
  if (long)
    hint =
      "This message is too long. Shorten it, or put the details in a file.";
  else if (working)
    hint = "You can send the next message when the AI has finished.";
  return (
    <form
      method="post"
      aria-label="Message"
      className="sticky bottom-0 -mx-1 mt-auto bg-zinc-50 px-1 pb-4 dark:bg-zinc-950"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <div className="grid gap-2 rounded-2xl border border-line bg-panel p-2 shadow-sm focus-within:border-accent">
        <label htmlFor={id} className="sr-only">
          Message to the AI
        </label>
        <textarea
          id={id}
          ref={input}
          value={text}
          rows={3}
          aria-describedby={id + "-hint"}
          aria-invalid={long || undefined}
          placeholder={
            chat === undefined
              ? "Describe the change you want, or ask about the code"
              : "Reply"
          }
          className="field-sizing-content max-h-[40dvh] min-h-16 w-full resize-none bg-transparent px-2 py-1.5 outline-none"
          onChange={(event) => {
            setText(event.target.value);
          }}
          onKeyDown={key}
        />
        <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
          {backends.length > 1 && (
            <Select
              aria-label="AI"
              className="h-9 w-auto"
              value={choice ?? backend}
              onChange={(event) => {
                setChoice(event.target.value);
              }}
            >
              {backends.map((name) => (
                <option key={name} value={name}>
                  {backendLabel(name)}
                </option>
              ))}
            </Select>
          )}
          <p
            id={id + "-hint"}
            className={cn(
              "order-last min-w-0 basis-full px-2 text-xs sm:order-none sm:flex-1 sm:basis-0",
              long ? "text-red-700 dark:text-red-300" : "text-muted",
            )}
          >
            {hint}
          </p>
          {working && task ? (
            <Button
              type="button"
              variant="outline"
              className="h-9"
              pending={stop.isPending}
              title={aiStatus(task.status).label}
              onClick={() => {
                stop.mutate({ task, action: "cancel" });
              }}
            >
              <Square />
              Stop
            </Button>
          ) : (
            <Button
              type="submit"
              className="h-9"
              disabled={!ready}
              pending={send.isPending}
            >
              <ArrowUp />
              Send
            </Button>
          )}
        </div>
      </div>
    </form>
  );
}
