"use client";
import {
  useEffect,
  useId,
  useImperativeHandle,
  useRef,
  useState,
  type ClipboardEvent,
  type KeyboardEvent,
  type Ref,
} from "react";
import { useRouter } from "next/navigation";
import {
  ArrowUp,
  ChevronDown,
  FileText,
  Gauge,
  Paperclip,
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
  chatLink,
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
  type PlanWindow,
} from "./chat-model";

type Attachment = {
  key: string;
  name: string;
  size: number;
  /** An object URL for images. */
  preview?: string;
  /** Set once the file is uploaded. */
  secret?: string;
};

/** Lets the page hand dropped files to the composer. */
export type ComposerHandle = { add: (files: File[]) => void };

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

let serial = 0;

export function Composer({
  project,
  chat,
  task,
  last,
  options,
  context,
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
  handle: Ref<ComposerHandle>;
}) {
  const id = useId();
  const router = useRouter();
  const hydrated = useHydrated();
  const [text, setText] = useState("");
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
  }));

  function paste(event: ClipboardEvent<HTMLTextAreaElement>) {
    const data = event.clipboardData;
    const pasted = [...data.files];
    if (pasted.length > 0) {
      event.preventDefault();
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
      return;
    }
    const content = data.getData("text/plain");
    if (content.length > LONG_PASTE) {
      event.preventDefault();
      const name = "pasted-text-" + String(files.length + 1) + ".txt";
      void add([new File([content], name, { type: "text/plain" })]);
    }
  }

  const working = !!task;
  const long = messageTooLong(text);
  const uploading = files.some((file) => !file.secret);
  const ready =
    hydrated &&
    (!!text.trim() || files.length > 0) &&
    !long &&
    !uploading &&
    !working;
  function submit() {
    if (!ready || send.isPending) return;
    send.mutate(
      {
        message: text.trim(),
        model: model === DEFAULT ? undefined : model,
        effort: effort === DEFAULT ? undefined : effort,
        attachments: files.flatMap((file) => file.secret ?? []),
      },
      {
        onSuccess: (detail) => {
          setText("");
          setFiles([]);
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
  return (
    <form
      method="post"
      aria-label="Message"
      className="grid min-w-0 gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <div className="grid min-w-0 gap-1 rounded-2xl border border-line bg-panel p-2 shadow-sm focus-within:border-accent">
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
        <div className="flex min-w-0 items-center gap-1">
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
          <p
            id={id + "-hint"}
            className="hidden min-w-0 flex-1 truncate px-2 text-right text-xs text-muted md:block"
          >
            {working
              ? "You can send the next message when the AI has finished"
              : uploading
                ? "Uploading…"
                : "Enter sends, Shift+Enter adds a line"}
          </p>
          <span className="flex-1 md:hidden" />
          {working ? (
            <Button
              type="button"
              variant="outline"
              className="h-9 shrink-0 px-3"
              aria-label="Stop"
              pending={stop.isPending}
              onClick={() => {
                stop.mutate({ task, action: "cancel" });
              }}
            >
              <Square className="fill-current" />
              <span className="hidden sm:inline">Stop</span>
            </Button>
          ) : (
            <Button
              type="submit"
              size="icon"
              className="size-9 shrink-0"
              aria-label="Send"
              title="Send"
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
