"use client";
import {
  useCallback,
  useEffect,
  useId,
  useState,
  type KeyboardEvent,
  type RefObject,
} from "react";
import { useQuery } from "@tanstack/react-query";
import { Sparkles } from "lucide-react";
import { api, read } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { useAiSettings } from "@/features/ai/api";
import { BOT_USERNAME, canStart } from "@/features/ai/model";

/** `@name` being typed just before the caret, if any. */
export function mentionQuery(text: string, caret: number) {
  const match = /(^|[\s(])@([A-Za-z0-9_.-]{0,60})$/.exec(text.slice(0, caret));
  if (!match) return null;
  return { start: caret - match[2].length - 1, query: match[2] };
}

/** Replaces the `@query` at `start…caret` with `@username `. */
export function applyMention(
  text: string,
  start: number,
  caret: number,
  username: string,
) {
  const insert = "@" + username + " ";
  return {
    text: text.slice(0, start) + insert + text.slice(caret),
    caret: start + insert.length,
  };
}

export type MentionProject = {
  id: number;
  access_level: number;
  archived: boolean;
};

type Candidate = {
  username: string;
  name: string;
  bot?: boolean;
};

/**
 * `@` autocomplete for the Markdown editor: project members, and
 * `@bigit-bot` when AI assist is available and the viewer may use it.
 * The editor forwards its keydown events to `handlers.current` first.
 */
export function MentionSuggestions({
  project,
  textarea,
  onChange,
  handlers,
}: {
  project: MentionProject;
  textarea: RefObject<HTMLTextAreaElement | null>;
  onChange: (value: string, caret: number) => void;
  handlers: RefObject<
    ((event: KeyboardEvent<HTMLTextAreaElement>) => boolean) | null
  >;
}) {
  const id = useId();
  const [state, setState] = useState<{ start: number; query: string } | null>(
    null,
  );
  const [active, setActive] = useState(0);
  const [dismissed, setDismissed] = useState<number>();
  const ai = useAiSettings(project);
  // `@bigit-bot` answers, reviews, implements or triages (docs/AI_AGENTS.md).
  const bot = (
    ["mention_answer", "mr_review", "implement_issue", "triage"] as const
  ).some((kind) => canStart(ai.data, project, kind));
  const query = state?.query ?? "";
  const members = useQuery({
    queryKey: ["mentions", project.id, query],
    enabled: state !== null,
    staleTime: 60_000,
    queryFn: () =>
      read(
        api.GET("/api/v1/projects/{id}/members/all", {
          params: {
            path: { id: String(project.id) },
            query: { search: query || undefined, per_page: 8 },
          },
        }),
      ),
  });
  const lower = query.toLowerCase();
  const candidates: Candidate[] = [
    ...(bot && BOT_USERNAME.startsWith(lower)
      ? [{ username: BOT_USERNAME, name: "AI assistant", bot: true }]
      : []),
    ...(members.data ?? [])
      .filter((member) => member.username !== BOT_USERNAME)
      .map((member) => ({ username: member.username, name: member.name })),
  ].slice(0, 8);
  const open =
    state !== null && dismissed !== state.start && candidates.length > 0;
  const sync = useCallback(() => {
    const element = textarea.current;
    if (!element || document.activeElement !== element) {
      setState(null);
      return;
    }
    const next = mentionQuery(element.value, element.selectionStart);
    setState((current) =>
      current?.start === next?.start && current?.query === next?.query
        ? current
        : next,
    );
    setActive(0);
  }, [textarea]);
  useEffect(() => {
    const element = textarea.current;
    if (!element) return;
    const later = () => {
      // Let a click on a suggestion land before the list closes.
      setTimeout(sync, 150);
    };
    element.addEventListener("input", sync);
    element.addEventListener("click", sync);
    element.addEventListener("keyup", sync);
    element.addEventListener("blur", later);
    return () => {
      element.removeEventListener("input", sync);
      element.removeEventListener("click", sync);
      element.removeEventListener("keyup", sync);
      element.removeEventListener("blur", later);
    };
  }, [textarea, sync]);
  const choose = useCallback(
    (candidate: Candidate) => {
      const element = textarea.current;
      if (!element || !state) return;
      const result = applyMention(
        element.value,
        state.start,
        element.selectionStart,
        candidate.username,
      );
      setState(null);
      onChange(result.text, result.caret);
      element.focus();
    },
    [textarea, state, onChange],
  );
  // Keys: arrows move, Enter or Tab picks, Escape closes.
  useEffect(() => {
    handlers.current = (event) => {
      if (!open || event.ctrlKey || event.metaKey || event.altKey) return false;
      const count = candidates.length;
      switch (event.key) {
        case "ArrowDown":
          setActive((index) => (index + 1) % count);
          break;
        case "ArrowUp":
          setActive((index) => (index - 1 + count) % count);
          break;
        case "Enter":
        case "Tab": {
          const candidate = candidates[Math.min(active, count - 1)];
          choose(candidate);
          break;
        }
        case "Escape":
          setDismissed(state.start);
          break;
        default:
          return false;
      }
      event.preventDefault();
      event.stopPropagation();
      return true;
    };
    return () => {
      handlers.current = null;
    };
  });
  // The textarea is the combobox; the list is its popup.
  useEffect(() => {
    const element = textarea.current;
    if (!element) return;
    element.setAttribute("aria-autocomplete", "list");
    if (open) {
      element.setAttribute("aria-controls", id);
      element.setAttribute("aria-expanded", "true");
      element.setAttribute(
        "aria-activedescendant",
        id + "-" + String(Math.min(active, candidates.length - 1)),
      );
    } else {
      element.setAttribute("aria-expanded", "false");
      element.removeAttribute("aria-controls");
      element.removeAttribute("aria-activedescendant");
    }
  }, [textarea, open, id, active, candidates.length]);
  if (!open) return null;
  const showBotHint = candidates.some((candidate) => candidate.bot);
  return (
    <div className="absolute inset-x-2 top-full z-30 mt-1 overflow-hidden rounded-lg border border-line bg-panel shadow-lg">
      <ul
        id={id}
        role="listbox"
        aria-label="Mention someone"
        className="max-h-64 overflow-y-auto py-1"
      >
        {candidates.map((candidate, index) => (
          <li
            key={candidate.username}
            id={id + "-" + String(index)}
            role="option"
            aria-selected={index === Math.min(active, candidates.length - 1)}
            onMouseDown={(event) => {
              event.preventDefault();
              choose(candidate);
            }}
            onMouseEnter={() => {
              setActive(index);
            }}
            className={cn(
              "flex cursor-pointer items-center gap-2 px-3 py-1.5 text-sm",
              index === Math.min(active, candidates.length - 1) &&
                "bg-indigo-50 dark:bg-zinc-800",
            )}
          >
            {candidate.bot && (
              <Sparkles
                size={14}
                aria-hidden
                className="text-violet-600 dark:text-violet-300"
              />
            )}
            <span className="font-medium">@{candidate.username}</span>
            <span className="min-w-0 truncate text-muted">
              {candidate.name}
            </span>
          </li>
        ))}
      </ul>
      {showBotHint && (
        <p className="border-t border-line px-3 py-1.5 text-xs text-muted">
          <code>@bigit-bot implement</code> on an issue,{" "}
          <code>@bigit-bot review</code> on a merge request, or{" "}
          <code>@bigit-bot &lt;question&gt;</code>.
        </p>
      )}
    </div>
  );
}
