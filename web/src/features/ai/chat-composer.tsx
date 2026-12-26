"use client";
import {
  useEffect,
  useId,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  type ClipboardEvent,
  type KeyboardEvent,
  type Ref,
} from "react";
import {
  ArrowUp,
  ChevronDown,
  Clock,
  FileText,
  GitCommitHorizontal,
  Gauge,
  Paperclip,
  Rocket,
  Square,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Spinner } from "@/components/ui/spinner";
import type { Project } from "@/features/issues/model";
import { projectMarkdownTools, UPLOAD_LIMIT } from "@/features/markdown/tools";
import { describeFailure } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { useHydrated } from "@/features/shared/hydrated";
import { cn } from "@/lib/utils";
import { useTaskAction } from "./api";
import { useSendMessage } from "./chat-api";
import {
  effortHint,
  effortLabel,
  familyHint,
  familyLabel,
  LONG_PASTE,
  MAX_FILES,
  messageTooLong,
  percent,
  shortCount,
  type ChatOptions,
  type ChatTurn,
  type OutgoingMessage,
  type PlanWindow,
} from "./chat-model";
import { Pin } from "./preview";
import type { PageNote } from "./preview-model";

type Attachment = {
  key: string;
  name: string;
  size: number;
  /** An object URL for images. */
  preview?: string;
  /** Set once the file is uploaded. */
  secret?: string;
};

/** Lets the page hand files and text to the composer. */
export type ComposerHandle = {
  add: (files: File[]) => void;
  /** Puts an earlier message back into the box, to change and send again. */
  fill: (text: string) => void;
};

/** A message written while the AI was still working. */
type Waiting = { text: string; files: Attachment[]; notes: PageNote[] };

const DEFAULT = "default";
const STORE = "bgit.ai-chat.options";

function stored(): { model?: string; effort?: string } {
  try {
    const value: unknown = JSON.parse(localStorage.getItem(STORE) ?? "{}");
    return value && typeof value === "object" ? value : {};
  } catch {
    return {};
  }
}

/** The newest version of a handler, for effects that must not run again for it. */
function useLatest<T>(value: T) {
  const latest = useRef(value);
  useLayoutEffect(() => {
    latest.current = value;
  });
  return latest;
}

/** What was typed but not sent, kept for this browser tab. */
const draftKey = (project: number, chat: number | undefined) =>
  "bgit.ai-chat.draft." + String(project) + "." + String(chat ?? "new");
function readDraft(key: string) {
  try {
    return sessionStorage.getItem(key) ?? "";
  } catch {
    return "";
  }
}
function saveDraft(key: string, text: string) {
  try {
    if (text) sessionStorage.setItem(key, text);
    else sessionStorage.removeItem(key);
  } catch {
    // Private browsing or full: the draft lives in the page only.
  }
}

const editable = (target: EventTarget | null) =>
  target instanceof HTMLElement &&
  (target.isContentEditable ||
    /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName));

let serial = 0;

export function Composer({
  project,
  chat,
  task,
  last,
  options,
  context,
  deployDefault,
  notes,
  onNotes,
  onSent,
  handle,
}: {
  project: Project;
  chat?: number;
  /** The task being worked on now. */
  task?: ChatTurn["task"];
  /** The newest turn: its model and effort carry on. */
  last?: ChatTurn;
  options?: ChatOptions;
  context: { tokens?: number; window?: number };
  /** The project's setting for new chats. */
  deployDefault: boolean;
  /** Notes made on the site, sent with the message. */
  notes: PageNote[];
  onNotes: (notes: PageNote[]) => void;
  /** A chat took a message. */
  onSent: (chat: number) => void;
  handle: Ref<ComposerHandle>;
}) {
  const id = useId();
  const hydrated = useHydrated();
  const draft = draftKey(project.id, chat);
  const [typed, setTyped] = useState<string>();
  // The server renders an empty box; the draft appears once the page runs.
  const text = typed ?? (hydrated ? readDraft(draft) : "");
  const setText = (next: string) => {
    setTyped(next);
    saveDraft(draft, next);
  };
  const [waiting, setWaiting] = useState<Waiting>();
  const [picksDeploy, setPicksDeploy] = useState<boolean>();
  const [files, setFiles] = useState<Attachment[]>([]);
  const [picked, setPicked] = useState<{ model?: string; effort?: string }>({});
  const send = useSendMessage(project, chat);
  const stop = useTaskAction(project);
  const input = useRef<HTMLTextAreaElement>(null);
  const chooser = useRef<HTMLInputElement>(null);
  const previews = useRef(new Set<string>());
  useEffect(() => {
    const urls = previews.current;
    return () => {
      for (const url of urls) URL.revokeObjectURL(url);
    };
  }, []);
  // The choice for this message, else the chat's, else the last one made anywhere.
  const kept = hydrated ? stored() : {};
  const choice = (key: "model" | "effort", known: string[] | undefined) => {
    const value =
      picked[key] ?? (last ? (last[key] ?? DEFAULT) : kept[key]) ?? DEFAULT;
    return value === DEFAULT || known?.includes(value) ? value : DEFAULT;
  };
  const model = choice("model", options?.models);
  const effort = choice("effort", options?.efforts);
  const deploy = picksDeploy ?? last?.deploy ?? deployDefault;
  function pick(next: { model?: string; effort?: string }) {
    setPicked((current) => ({ ...current, ...next }));
    try {
      localStorage.setItem(STORE, JSON.stringify({ model, effort, ...next }));
    } catch {
      // Private browsing: the choice holds for this page only.
    }
  }

  async function add(list: File[]) {
    const room = MAX_FILES - files.length;
    if (list.length > room)
      toast.error(
        "A message can carry " + String(MAX_FILES) + " files at most.",
      );
    const { upload } = projectMarkdownTools(project.id);
    await Promise.all(
      list.slice(0, Math.max(0, room)).map(async (file) => {
        if (file.size > UPLOAD_LIMIT) {
          toast.error(file.name + " is larger than 10 MiB.");
          return;
        }
        if (file.size === 0) {
          toast.error(file.name + " is empty.");
          return;
        }
        serial += 1;
        const key = String(serial);
        const preview = /^image\/(png|jpeg|gif|webp)$/.test(file.type)
          ? URL.createObjectURL(file)
          : undefined;
        if (preview) previews.current.add(preview);
        setFiles((now) => [
          ...now,
          { key, name: file.name || "file", size: file.size, preview },
        ]);
        try {
          const done = await upload(file);
          const secret = done.url.split("/")[2];
          setFiles((now) =>
            now.map((f) =>
              f.key === key ? { ...f, secret, name: done.alt } : f,
            ),
          );
        } catch (error) {
          setFiles((now) => now.filter((f) => f.key !== key));
          toast.error(file.name + ": " + describeFailure(error));
        }
      }),
    );
  }
  useImperativeHandle(handle, () => ({
    add: (list) => {
      void add(list);
      input.current?.focus();
    },
    fill: (value) => {
      setText(value);
      input.current?.focus();
    },
  }));

  /** Takes files, and text too long to read in the box; `false`: not for us. */
  function take(data: DataTransfer) {
    const pasted = [...data.files];
    if (pasted.length > 0) {
      // Browsers call every pasted screenshot "image.png".
      void add(
        pasted.map((file, i) =>
          file.name === "image.png"
            ? new File(
                [file],
                "pasted-image-" + String(files.length + i + 1) + ".png",
                { type: file.type },
              )
            : file,
        ),
      );
      return true;
    }
    const content = data.getData("text/plain");
    if (content.length > LONG_PASTE) {
      const name = "pasted-text-" + String(files.length + 1) + ".txt";
      void add([new File([content], name, { type: "text/plain" })]);
      return true;
    }
    return false;
  }
  function paste(event: ClipboardEvent<HTMLTextAreaElement>) {
    if (take(event.clipboardData)) event.preventDefault();
  }
  // Ctrl+V works wherever the focus is: files also from another field (a note),
  // text only when no field would take it.
  const pasteAnywhere = useLatest((event: globalThis.ClipboardEvent) => {
    const data = event.clipboardData;
    if (event.defaultPrevented || !data || event.target === input.current)
      return;
    if (editable(event.target) && data.files.length === 0) return;
    event.preventDefault();
    if (!take(data)) setText(text + data.getData("text/plain"));
    if (!editable(event.target)) input.current?.focus();
  });
  useEffect(() => {
    const listen = (event: globalThis.ClipboardEvent) => {
      pasteAnywhere.current(event);
    };
    document.addEventListener("paste", listen);
    return () => {
      document.removeEventListener("paste", listen);
    };
  }, [pasteAnywhere]);

  const working = !!task;
  const long = messageTooLong(text);
  const uploading = files.some((file) => !file.secret);
  const ready =
    hydrated &&
    (!!text.trim() || files.length > 0 || notes.length > 0) &&
    !long &&
    !uploading;
  function deliver(
    message: Waiting,
    onSuccess: () => void,
    onError?: () => void,
  ) {
    const body: OutgoingMessage = {
      message: message.text.trim(),
      model: model === DEFAULT ? undefined : model,
      effort: effort === DEFAULT ? undefined : effort,
      attachments: message.files.flatMap((file) => file.secret ?? []),
      page_notes: message.notes,
      deploy,
    };
    send.mutate(body, {
      onSuccess: (detail) => {
        onSuccess();
        onSent(detail.chat.id);
      },
      onError,
    });
  }
  const clear = () => {
    setText("");
    setFiles([]);
    onNotes([]);
  };
  function submit() {
    if (!ready || send.isPending) return;
    const message = { text, files, notes };
    if (working) {
      if (waiting) {
        toast.error("One message is already waiting. Change that one instead.");
        return;
      }
      setWaiting(message);
      clear();
      return;
    }
    deliver(message, () => {
      clear();
      input.current?.focus();
    });
  }
  /** Back into the box, in front of what was written since. */
  function takeBack(message: Waiting) {
    setWaiting(undefined);
    setText([message.text, text].filter(Boolean).join("\n\n"));
    setFiles((now) => [...message.files, ...now].slice(0, MAX_FILES));
    onNotes([...message.notes, ...notes].slice(0, 10));
    input.current?.focus();
  }
  const sendWaiting = useLatest(() => {
    const message = waiting;
    if (!message || send.isPending) return;
    setWaiting(undefined);
    deliver(
      message,
      () => undefined,
      () => {
        takeBack(message);
      },
    );
  });
  useEffect(() => {
    if (!working) sendWaiting.current();
  }, [working, sendWaiting]);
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
  return (
    <form
      method="post"
      aria-label="Message"
      className="@container grid min-w-0 gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <div className="grid min-w-0 gap-1 rounded-2xl border border-line bg-panel p-2 shadow-sm focus-within:border-accent">
        {waiting && (
          <div className="flex min-w-0 items-center gap-2 rounded-lg bg-zinc-100 px-3 py-2 text-sm dark:bg-zinc-800">
            <Clock size={15} aria-hidden className="shrink-0 text-muted" />
            <p className="min-w-0 flex-1 truncate">
              <span className="text-muted">
                Sent when the AI finishes, while this page is open:{" "}
              </span>
              {waiting.text.trim() ||
                String(waiting.files.length + waiting.notes.length) +
                  " attached"}
            </p>
            <button
              type="button"
              className="shrink-0 cursor-pointer font-medium text-accent hover:underline"
              onClick={() => {
                takeBack(waiting);
              }}
            >
              Edit
            </button>
          </div>
        )}
        {notes.length > 0 && (
          <ul aria-label="Notes on the site" className="grid min-w-0 gap-1 p-1">
            {notes.map((note, i) => (
              <li
                key={note.path + (note.selector ?? "") + String(i)}
                className="flex min-w-0 items-center gap-2 rounded-lg border border-line px-2 py-1.5 text-sm"
              >
                <Pin number={i + 1} />
                <span className="min-w-0 flex-1 truncate" title={note.note}>
                  {note.note}
                </span>
                <code
                  className="hidden max-w-[40%] truncate text-xs text-muted sm:block"
                  title={note.path + " " + (note.selector ?? "")}
                >
                  {note.label}
                </code>
                <button
                  type="button"
                  aria-label={"Remove note " + String(i + 1)}
                  className="shrink-0 cursor-pointer rounded p-1 text-muted hover:bg-zinc-100 hover:text-accent dark:hover:bg-zinc-800"
                  onClick={() => {
                    onNotes(notes.filter((n) => n !== note));
                  }}
                >
                  <X size={14} aria-hidden />
                </button>
              </li>
            ))}
          </ul>
        )}
        {files.length > 0 && (
          <ul
            aria-label="Attached files"
            className="flex min-w-0 flex-wrap gap-2 p-1"
          >
            {files.map((file) => (
              <li key={file.key} className="min-w-0">
                <FileChip
                  name={file.name}
                  preview={file.preview}
                  busy={!file.secret}
                  onRemove={() => {
                    setFiles((now) => now.filter((f) => f.key !== file.key));
                    input.current?.focus();
                  }}
                />
              </li>
            ))}
          </ul>
        )}
        <label htmlFor={id} className="sr-only">
          Message to the AI
        </label>
        <textarea
          id={id}
          ref={input}
          value={text}
          rows={2}
          aria-describedby={id + "-hint"}
          aria-invalid={long || undefined}
          placeholder={
            chat === undefined
              ? "Describe the change you want, or ask about the code"
              : working
                ? "Write the next message"
                : "Reply"
          }
          className="field-sizing-content max-h-[35dvh] min-h-14 w-full resize-none bg-transparent px-2 py-1.5 text-base outline-none sm:text-sm"
          onChange={(event) => {
            setText(event.target.value);
          }}
          onKeyDown={key}
          onPaste={paste}
        />
        {long && (
          <p
            role="alert"
            className="px-2 text-sm text-red-700 dark:text-red-300"
          >
            This message is too long. Shorten it, or attach the details as a
            file.
          </p>
        )}
        <div className="flex min-w-0 flex-wrap items-center gap-1">
          <input
            ref={chooser}
            type="file"
            multiple
            className="hidden"
            aria-label="Files to attach"
            tabIndex={-1}
            onChange={(event) => {
              void add([...(event.target.files ?? [])]);
              event.target.value = "";
            }}
          />
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-9 shrink-0"
            aria-label="Attach files"
            title="Attach files. You can also paste or drop them."
            disabled={!hydrated || files.length >= MAX_FILES}
            onClick={() => chooser.current?.click()}
          >
            <Paperclip />
          </Button>
          <Choice
            label="Model"
            value={model}
            name={model === DEFAULT ? "Default model" : familyLabel(model)}
            items={(options?.models ?? []).map((value) => ({
              value,
              label: familyLabel(value),
              hint: familyHint(value),
            }))}
            standard="Claude Code’s default for your plan"
            onPick={(value) => {
              pick({ model: value });
            }}
          />
          <Choice
            label="Effort"
            icon
            value={effort}
            name={effort === DEFAULT ? "Default effort" : effortLabel(effort)}
            items={(options?.efforts ?? []).map((value) => ({
              value,
              label: effortLabel(value),
              hint: effortHint(value),
            }))}
            standard="The model’s own default"
            onPick={(value) => {
              pick({ effort: value });
            }}
          />
          <DeployChoice
            branch={project.default_branch}
            deploy={deploy}
            onPick={setPicksDeploy}
          />
          <p
            id={id + "-hint"}
            className="hidden min-w-0 flex-1 truncate px-2 text-right text-xs text-muted @2xl:block"
          >
            {uploading
              ? "Uploading…"
              : working
                ? "Enter sends this when the AI has finished"
                : "Enter sends, Shift+Enter adds a line"}
          </p>
          <span className="flex-1 @2xl:hidden" />
          {working && (
            <Button
              type="button"
              variant="outline"
              className="ml-auto h-9 shrink-0 px-3"
              aria-label="Stop"
              pending={stop.isPending}
              onClick={() => {
                stop.mutate({ task, action: "cancel" });
              }}
            >
              <Square className="fill-current" />
              <span className="hidden sm:inline">Stop</span>
            </Button>
          )}
          {(!working || ready) && (
            <Button
              type="submit"
              size="icon"
              className={cn("size-9 shrink-0", !working && "ml-auto")}
              aria-label={working ? "Send when the AI has finished" : "Send"}
              title={working ? "Send when the AI has finished" : "Send"}
              disabled={!ready}
              pending={send.isPending}
            >
              <ArrowUp />
            </Button>
          )}
        </div>
      </div>
      <Meters context={context} limits={options?.limits ?? undefined} />
    </form>
  );
}

export function FileChip({
  name,
  preview,
  busy = false,
  onRemove,
}: {
  name: string;
  preview?: string;
  busy?: boolean;
  onRemove?: () => void;
}) {
  return (
    <span className="flex h-11 max-w-60 min-w-0 items-center gap-2 rounded-lg border border-line bg-panel pr-2 text-sm">
      <span className="flex size-[42px] shrink-0 items-center justify-center overflow-hidden rounded-l-[7px] bg-zinc-100 dark:bg-zinc-800">
        {busy ? (
          <Spinner size="sm" />
        ) : preview ? (
          // eslint-disable-next-line @next/next/no-img-element -- an object URL or a same-origin upload
          <img src={preview} alt="" className="size-full object-cover" />
        ) : (
          <FileText size={18} className="text-muted" aria-hidden />
        )}
      </span>
      <span className="truncate" title={name}>
        {name}
      </span>
      {onRemove && (
        <button
          type="button"
          aria-label={"Remove " + name}
          className="shrink-0 cursor-pointer rounded p-1 text-muted hover:bg-zinc-100 hover:text-accent dark:hover:bg-zinc-800"
          onClick={onRemove}
        >
          <X size={14} aria-hidden />
        </button>
      )}
    </span>
  );
}

function Choice({
  label,
  name,
  value,
  items,
  standard,
  icon = false,
  onPick,
}: {
  label: string;
  /** The choice in effect. */
  name: string;
  value: string;
  items: { value: string; label: string; hint?: string }[];
  /** What the default means. */
  standard: string;
  icon?: boolean;
  onPick: (value: string) => void;
}) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          className="h-9 min-w-0 gap-1.5 px-2 sm:px-2.5"
          aria-label={label + ": " + name}
        >
          {icon && <Gauge className="hidden text-muted sm:block" />}
          <span className="truncate">{name}</span>
          <ChevronDown className="hidden text-muted sm:block" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent side="top" align="start" className="w-72">
        <DropdownMenuLabel className="py-1 text-xs text-muted">
          {label}
        </DropdownMenuLabel>
        <DropdownMenuRadioGroup value={value} onValueChange={onPick}>
          <DropdownMenuRadioItem value={DEFAULT} hint={standard}>
            Default
          </DropdownMenuRadioItem>
          {items.map((item) => (
            <DropdownMenuRadioItem
              key={item.value}
              value={item.value}
              hint={item.hint}
            >
              {item.label}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** What happens to the change once it is committed. */
function DeployChoice({
  branch,
  deploy,
  onPick,
}: {
  branch: string;
  deploy: boolean;
  onPick: (deploy: boolean) => void;
}) {
  const name = deploy ? "Commit and deploy" : "Commit only";
  const Icon = deploy ? Rocket : GitCommitHorizontal;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          type="button"
          variant="ghost"
          className={cn(
            "h-9 min-w-0 gap-1.5 px-2 sm:px-2.5",
            deploy &&
              "bg-amber-100 text-amber-950 hover:bg-amber-200 dark:bg-amber-400/15 dark:text-amber-100 dark:hover:bg-amber-400/25",
          )}
          aria-label={"After the change: " + name}
          title={name}
        >
          <Icon />
          <span className="hidden truncate @md:inline">{name}</span>
          <ChevronDown className="hidden sm:block" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent side="top" align="start" className="w-80">
        <DropdownMenuLabel className="py-1 text-xs text-muted">
          After the change
        </DropdownMenuLabel>
        <DropdownMenuRadioGroup
          value={deploy ? "deploy" : "commit"}
          onValueChange={(value) => {
            onPick(value === "deploy");
          }}
        >
          <DropdownMenuRadioItem
            value="commit"
            hint={
              "Commit to " +
              branch +
              " and build it. The deployment waits until you start it."
            }
          >
            Commit only
          </DropdownMenuRadioItem>
          <DropdownMenuRadioItem
            value="deploy"
            hint="Also start the deploy job when the build has passed. Nobody reviews the change first."
          >
            Commit and deploy
          </DropdownMenuRadioItem>
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Context of this chat, and the 5-hour and weekly limits of the plan. */
function Meters({
  context,
  limits,
}: {
  context: { tokens?: number; window?: number };
  limits?: NonNullable<ChatOptions["limits"]>;
}) {
  const format = useFormat();
  const time = (at: string, withDay: boolean) =>
    new Intl.DateTimeFormat(format.locale, {
      hour: "2-digit",
      minute: "2-digit",
      ...(withDay ? { weekday: "short" } : {}),
    }).format(new Date(at));
  const plan = (value: PlanWindow, weekly: boolean) =>
    value.resets_at ? "resets " + time(value.resets_at, weekly) : undefined;
  const { tokens, window } = context;
  return (
    <div
      role="group"
      aria-label="Usage"
      className="grid min-w-0 grid-cols-3 gap-3 px-2 text-xs sm:gap-6"
    >
      <Meter
        label="Context"
        used={
          tokens !== undefined && window ? percent(tokens, window) : undefined
        }
        detail={
          tokens === undefined
            ? undefined
            : shortCount(tokens) +
              (window ? " of " + shortCount(window) : " tokens")
        }
        empty="Shown after the first answer"
        title="How much of the model’s memory the last answer used. Every message starts with the conversation so far."
      />
      <Meter
        label="5-hour limit"
        used={limits?.five_hour?.used_percent}
        detail={limits?.five_hour ? plan(limits.five_hour, false) : undefined}
        empty="Shown after the next answer"
        title={
          limits
            ? "Your Claude plan, as of " + format.dateTime(limits.updated_at)
            : undefined
        }
      />
      <Meter
        label="Weekly limit"
        used={limits?.seven_day?.used_percent}
        detail={limits?.seven_day ? plan(limits.seven_day, true) : undefined}
        empty="Shown after the next answer"
        title={
          limits
            ? "Your Claude plan, as of " + format.dateTime(limits.updated_at)
            : undefined
        }
      />
    </div>
  );
}

function Meter({
  label,
  used,
  detail,
  empty,
  title,
}: {
  label: string;
  /** 0 to 100. */
  used?: number;
  detail?: string;
  /** Said when nothing is known yet. */
  empty: string;
  title?: string;
}) {
  const value = used === undefined ? undefined : Math.round(used);
  return (
    <div className="grid min-w-0 content-start gap-1" title={title}>
      <p className="flex min-w-0 flex-wrap justify-between gap-x-2">
        <span className="font-medium">{label}</span>
        {value !== undefined && (
          <span className="text-muted">{100 - value}% left</span>
        )}
      </p>
      <div
        role="meter"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={value ?? 0}
        aria-valuetext={
          value === undefined
            ? "Not known yet"
            : String(value) + "% used, " + String(100 - value) + "% left"
        }
        className="h-1 overflow-hidden rounded-full bg-zinc-200 dark:bg-zinc-800"
      >
        <div
          className={cn(
            "h-full rounded-full",
            (value ?? 0) >= 90
              ? "bg-red-600 dark:bg-red-400"
              : (value ?? 0) >= 75
                ? "bg-amber-500"
                : "bg-accent",
          )}
          style={{ width: String(value ?? 0) + "%" }}
        />
      </div>
      <p className="min-w-0 text-muted">
        {value === undefined && !detail
          ? empty
          : [value === undefined ? undefined : String(value) + "% used", detail]
              .filter(Boolean)
              .join(" · ")}
      </p>
    </div>
  );
}
