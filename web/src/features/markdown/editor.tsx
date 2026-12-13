"use client";
import {
  useId,
  useLayoutEffect,
  useRef,
  useSyncExternalStore,
  type KeyboardEvent,
  type RefObject,
} from "react";
import {
  Bold,
  Code,
  Italic,
  Link2,
  List,
  ListChecks,
  ListOrdered,
  TextQuote,
} from "lucide-react";
import { cn } from "@/lib/utils";
import {
  format,
  markdownBytes,
  MARKDOWN_LIMIT,
  SHORTCUTS,
  type Action,
} from "./format";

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

/**
 * Markdown textarea with a formatting toolbar, GitLab keyboard shortcuts
 * (Ctrl/⌘ + B, I, K; Ctrl/⌘ + Enter submits), autosize and size feedback.
 * Preview and uploads are not offered: the API has no endpoints for them yet.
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
}) {
  const id = useId();
  const mac = useMac();
  const own = useRef<HTMLTextAreaElement>(null);
  const ref = textareaRef ?? own;
  const selection = useRef<[number, number] | null>(null);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    element.style.height = "auto";
    element.style.height =
      String(Math.max(minHeight, element.scrollHeight + 2)) + "px";
    if (selection.current) {
      element.setSelectionRange(...selection.current);
      selection.current = null;
    }
  }, [value, minHeight, ref]);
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
  function keydown(event: KeyboardEvent<HTMLTextAreaElement>) {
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
        "min-w-0 rounded-lg border border-zinc-300 bg-panel shadow-xs focus-within:border-accent dark:border-zinc-600",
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
        <div
          role="group"
          aria-label="Formatting"
          className="ml-auto flex flex-wrap items-center"
        >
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
                className="grid size-8 cursor-pointer place-items-center rounded-md text-muted hover:bg-zinc-100 hover:text-zinc-950 disabled:cursor-not-allowed disabled:opacity-50 dark:hover:bg-zinc-800 dark:hover:text-zinc-50"
              >
                <Icon size={16} aria-hidden />
              </button>
            );
          })}
        </div>
      </div>
      <textarea
        ref={ref}
        id={id}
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
        style={{ minHeight }}
        className="block max-h-[60vh] w-full resize-y bg-transparent px-3 py-2.5 font-normal leading-6 outline-none placeholder:text-muted disabled:opacity-60"
      />
      <div
        id={hint}
        className="flex flex-wrap items-center justify-between gap-2 border-t border-line px-3 py-1.5 text-xs text-muted"
      >
        <span>
          Markdown is supported
          {onSubmit ? " · " + mod + "Enter to submit" : ""}
        </span>
        <span
          aria-live="polite"
          className={cn(over && "font-medium text-red-700 dark:text-red-300")}
        >
          {over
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
