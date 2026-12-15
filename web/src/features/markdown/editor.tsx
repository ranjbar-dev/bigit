"use client";
import { Loading } from "@/components/ui/spinner";
import {
  useId,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type ClipboardEvent,
  type DragEvent,
  type KeyboardEvent,
  type RefObject,
} from "react";
import {
  Bold,
  Code,
  FileDiff,
  Italic,
  Link2,
  List,
  ListChecks,
  ListOrdered,
  Paperclip,
  TextQuote,
} from "lucide-react";
import { toast } from "sonner";
import { describeFailure } from "@/features/shared/form";
import { cn } from "@/lib/utils";
import {
  format,
  markdownBytes,
  MARKDOWN_LIMIT,
  SHORTCUTS,
  suggestionBlock,
  type Action,
} from "./format";
import { RenderedMarkdown } from "./rendered";
import { UPLOAD_LIMIT, useMarkdownTools } from "./tools";
import { MentionSuggestions } from "./mentions";

const subscribe = () => () => undefined;
/** Apple keyboards show ⌘ where others use Ctrl. */
function useMac() {
  return useSyncExternalStore(
    subscribe,
    () => /Mac|iPhone|iPad/.test(navigator.userAgent),
    () => false,
  );
}

const TOOLS: {
  action: Action;
  label: string;
  key?: string;
  icon: typeof Bold;
}[] = [
  { action: "bold", label: "Add bold text", key: "B", icon: Bold },
  { action: "italic", label: "Add italic text", key: "I", icon: Italic },
  { action: "code", label: "Insert code", icon: Code },
  { action: "link", label: "Add a link", key: "K", icon: Link2 },
  { action: "bullet", label: "Add a bullet list", icon: List },
  { action: "numbered", label: "Add a numbered list", icon: ListOrdered },
  { action: "task", label: "Add a checklist", icon: ListChecks },
  { action: "quote", label: "Insert a quote", icon: TextQuote },
];

const toolClass =
  "grid size-8 cursor-pointer place-items-center rounded-md text-muted hover:bg-zinc-100 hover:text-zinc-950 disabled:cursor-not-allowed disabled:opacity-50 dark:hover:bg-zinc-800 dark:hover:text-zinc-50";

/**
 * Markdown textarea with a formatting toolbar, GitLab keyboard shortcuts
 * (Ctrl/⌘ + B, I, K; Ctrl/⌘ + Enter submits), autosize and size feedback.
 * Inside a `ProjectMarkdown` provider it also offers a server-rendered
 * Preview tab and file uploads (button, drag and drop, paste).
 * `suggestion` (the text of a commented diff line) adds "Insert suggestion".
 */
export function MarkdownEditor({
  label,
  hideLabel = false,
  value,
  onChange,
  onSubmit,
  placeholder = "Write a comment…",
  disabled = false,
  autoFocus = false,
  minHeight = 120,
  textareaRef,
  suggestion,
}: {
  label: string;
  hideLabel?: boolean;
  value: string;
  onChange: (value: string) => void;
  onSubmit?: () => void;
  placeholder?: string;
  disabled?: boolean;
  autoFocus?: boolean;
  minHeight?: number;
  textareaRef?: RefObject<HTMLTextAreaElement | null>;
  suggestion?: string;
}) {
  const id = useId();
  const mac = useMac();
  const tools = useMarkdownTools();
  const own = useRef<HTMLTextAreaElement>(null);
  const file = useRef<HTMLInputElement>(null);
  const ref = textareaRef ?? own;
  const selection = useRef<[number, number] | null>(null);
  const mentionKeys = useRef<
    ((event: KeyboardEvent<HTMLTextAreaElement>) => boolean) | null
  >(null);
  // The newest text, so finished uploads replace their placeholder in it.
  const latest = useRef(value);
  latest.current = value;
  const [tab, setTab] = useState<"write" | "preview">("write");
  const [preview, setPreview] = useState<{
    text: string;
    html?: string;
    error?: string;
  }>();
  const [uploading, setUploading] = useState(0);
  const [uploadError, setUploadError] = useState("");
  const [dragging, setDragging] = useState(false);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element || tab !== "write") return;
    element.style.height = "auto";
    element.style.height =
      String(Math.max(minHeight, element.scrollHeight + 2)) + "px";
    if (selection.current) {
      element.setSelectionRange(...selection.current);
      selection.current = null;
    }
  }, [value, minHeight, ref, tab]);
  const bytes = markdownBytes(value);
  const over = bytes > MARKDOWN_LIMIT;
  const near = bytes > MARKDOWN_LIMIT * 0.9;
  const kib = (n: number) => (n / 1024).toFixed(n < 10240 ? 1 : 0);
  function apply(action: Action) {
    const element = ref.current;
    if (!element || disabled) return;
    const change = format(
      element.value,
      element.selectionStart,
      element.selectionEnd,
      action,
    );
    selection.current = [change.start, change.end];
    element.focus();
    onChange(
      element.value.slice(0, change.from) +
        change.insert +
        element.value.slice(change.to),
    );
  }
  function insert(text: string) {
    const element = ref.current;
    const current = latest.current;
    const start = element?.selectionStart ?? current.length;
    const end = element?.selectionEnd ?? current.length;
    selection.current = [start + text.length, start + text.length];
    onChange(current.slice(0, start) + text + current.slice(end));
  }
  async function upload(files: File[]) {
    if (!tools || disabled || !files.length) return;
    setUploadError("");
    for (const item of files) {
      const name = item.name || "file";
      if (item.size > UPLOAD_LIMIT) {
        setUploadError(name + " is larger than 10 MiB and can’t be attached.");
        continue;
      }
      const placeholder = "[Uploading " + name + "…]()";
      insert(placeholder + "\n");
      setUploading((n) => n + 1);
      try {
        const result = await tools.upload(item);
        onChange(latest.current.replace(placeholder, result.markdown));
      } catch (error) {
        onChange(latest.current.replace(placeholder + "\n", ""));
        const message =
          name + " couldn’t be attached. " + describeFailure(error);
        setUploadError(message);
        toast.error(message);
      } finally {
        setUploading((n) => n - 1);
      }
    }
  }
  async function showPreview() {
    setTab("preview");
    if (!tools || preview?.text === value) return;
    const text = value;
    setPreview({ text });
    if (!text.trim()) return;
    try {
      setPreview({ text, html: await tools.preview(text) });
    } catch (error) {
      setPreview({ text, error: describeFailure(error) });
    }
  }
  function paste(event: ClipboardEvent<HTMLTextAreaElement>) {
    const files = [...event.clipboardData.files];
    if (!tools || !files.length) return;
    event.preventDefault();
    void upload(files);
  }
  function drop(event: DragEvent<HTMLTextAreaElement>) {
    setDragging(false);
    const files = [...event.dataTransfer.files];
    if (!tools || !files.length) return;
    event.preventDefault();
    void upload(files);
  }
  function keydown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (mentionKeys.current?.(event)) return;
    if (!(event.ctrlKey || event.metaKey) || event.altKey) return;
    if (event.key === "Enter") {
      if (onSubmit) {
        event.preventDefault();
        onSubmit();
      }
      return;
    }
    const action = event.shiftKey
      ? undefined
      : SHORTCUTS[event.key.toLowerCase()];
    if (action) {
      event.preventDefault();
      event.stopPropagation();
      apply(action);
    }
  }
  const mod = mac ? "⌘" : "Ctrl+";
  const hint = id + "-hint";
  return (
    <div
      className={cn(
        "relative min-w-0 rounded-lg border border-zinc-300 bg-panel shadow-xs focus-within:border-accent has-[textarea:focus-visible]:outline-2 has-[textarea:focus-visible]:outline-offset-2 has-[textarea:focus-visible]:outline-accent dark:border-zinc-600",
        over && "border-red-500 dark:border-red-500",
      )}
    >
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-line px-2 py-1">
        <label
          htmlFor={id}
          className={cn("px-1 font-medium", hideLabel && "sr-only")}
        >
          {label}
        </label>
        {tools && (
          <div
            role="tablist"
            aria-label="Write or preview"
            className="flex gap-1"
          >
            {(["write", "preview"] as const).map((name) => (
              <button
                key={name}
                type="button"
                role="tab"
                aria-selected={tab === name}
                // The write panel is the text area; the preview panel exists
                // only while it is shown.
                aria-controls={
                  name === "write"
                    ? id
                    : tab === "preview"
                      ? id + "-preview"
                      : undefined
                }
                onClick={() => {
                  if (name === "write") setTab("write");
                  else void showPreview();
                }}
                className={cn(
                  "h-8 cursor-pointer rounded-md px-2.5 font-medium",
                  tab === name
                    ? "bg-zinc-100 text-zinc-950 dark:bg-zinc-800 dark:text-zinc-50"
                    : "text-muted hover:text-zinc-950 dark:hover:text-zinc-50",
                )}
              >
                {name === "write" ? "Write" : "Preview"}
              </button>
            ))}
          </div>
        )}
        {tab === "write" && (
          <div
            role="group"
            aria-label="Formatting"
            className="ml-auto flex flex-wrap items-center"
          >
            {suggestion !== undefined && (
              <button
                type="button"
                title="Insert suggestion"
                aria-label="Insert suggestion"
                aria-controls={id}
                disabled={disabled}
                onMouseDown={(event) => {
                  event.preventDefault();
                }}
                onClick={() => {
                  ref.current?.focus();
                  insert(suggestionBlock(suggestion));
                }}
                className={toolClass}
              >
                <FileDiff size={16} aria-hidden />
              </button>
            )}
            {TOOLS.map(({ action, label: name, key, icon: Icon }) => {
              const title = key ? name + " (" + mod + key + ")" : name;
              return (
                <button
                  key={action}
                  type="button"
                  title={title}
                  aria-label={title}
                  aria-controls={id}
                  disabled={disabled}
                  onMouseDown={(event) => {
                    event.preventDefault();
                  }}
                  onClick={() => {
                    apply(action);
                  }}
                  className={toolClass}
                >
                  <Icon size={16} aria-hidden />
                </button>
              );
            })}
            {tools && (
              <>
                <button
                  type="button"
                  title="Attach a file or image"
                  aria-label="Attach a file or image"
                  disabled={disabled}
                  onClick={() => {
                    file.current?.click();
                  }}
                  className={toolClass}
                >
                  <Paperclip size={16} aria-hidden />
                </button>
                <input
                  ref={file}
                  type="file"
                  multiple
                  hidden
                  tabIndex={-1}
                  aria-hidden
                  onChange={(event) => {
                    const files = [...(event.target.files ?? [])];
                    event.target.value = "";
                    void upload(files);
                  }}
                />
              </>
            )}
          </div>
        )}
      </div>
      {tab === "preview" && (
        <div
          id={id + "-preview"}
          role="tabpanel"
          aria-label="Preview"
          aria-busy={
            !!preview &&
            !preview.html &&
            !preview.error &&
            !!preview.text.trim()
          }
          style={{ minHeight }}
          className="px-3 py-2.5"
        >
          {!preview || !preview.text.trim() ? (
            <p className="text-muted">Nothing to preview.</p>
          ) : preview.error ? (
            <p role="alert" className="text-red-700 dark:text-red-300">
              The preview couldn’t be loaded. {preview.error}
            </p>
          ) : preview.html === undefined ? (
            <Loading variant="inline" label="Loading preview" />
          ) : (
            <RenderedMarkdown html={preview.html} />
          )}
        </div>
      )}
      <textarea
        ref={ref}
        id={id}
        hidden={tab !== "write"}
        value={value}
        disabled={disabled}
        autoFocus={autoFocus}
        placeholder={placeholder}
        aria-describedby={hint}
        aria-invalid={over || undefined}
        onChange={(event) => {
          onChange(event.target.value);
        }}
        onKeyDown={keydown}
        onPaste={paste}
        onDragOver={(event) => {
          if (!tools || !event.dataTransfer.types.includes("Files")) return;
          event.preventDefault();
          setDragging(true);
        }}
        onDragLeave={() => {
          setDragging(false);
        }}
        onDrop={drop}
        style={{ minHeight }}
        className={cn(
          "block max-h-[60vh] w-full resize-y bg-transparent px-3 py-2.5 font-normal leading-6 outline-none placeholder:text-muted disabled:opacity-60",
          dragging && "bg-indigo-50 dark:bg-indigo-400/10",
        )}
      />
      {tools?.project && tab === "write" && !disabled && (
        <MentionSuggestions
          project={tools.project}
          textarea={ref}
          handlers={mentionKeys}
          onChange={(text, caret) => {
            selection.current = [caret, caret];
            onChange(text);
          }}
        />
      )}
      <div
        id={hint}
        className="flex flex-wrap items-center justify-between gap-2 border-t border-line px-3 py-1.5 text-xs text-muted"
      >
        <span>
          Markdown is supported
          {tools ? " · Attach files by dragging, pasting or the paperclip" : ""}
          {onSubmit ? " · " + mod + "Enter to submit" : ""}
        </span>
        <span
          aria-live="polite"
          className={cn(
            (over || uploadError) &&
              "font-medium text-red-700 dark:text-red-300",
          )}
        >
          {uploading
            ? "Uploading " +
              String(uploading) +
              (uploading === 1 ? " file…" : " files…")
            : uploadError
              ? uploadError
              : over
                ? "Too long: " +
                  kib(bytes) +
                  " KiB of " +
                  kib(MARKDOWN_LIMIT) +
                  " KiB. Shorten it to save."
                : near
                  ? kib(bytes) + " KiB of " + kib(MARKDOWN_LIMIT) + " KiB used"
                  : ""}
        </span>
      </div>
    </div>
  );
}
