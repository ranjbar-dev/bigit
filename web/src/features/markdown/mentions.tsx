"use client";
import { UserAvatar, type AvatarUser } from "@/features/shared/avatar";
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

export type Trigger = "@" | "#" | "!";

/**
 * The reference being typed just before the caret: `@name` (a person),
 * `#12` or `#words` (an issue) or `!3` (a merge request), GitLab's
 * autocomplete triggers. `#` and `!` must follow a space, a bracket or the
 * start of the line, so headings (`# `, `##`) and `!=` in text don't open it.
 */
export function referenceQuery(text: string, caret: number) {
  const before = text.slice(0, caret);
  const mention = mentionQuery(text, caret);
  if (mention) return { trigger: "@" as Trigger, ...mention };
  const match = /(^|[\s(\[])([#!])([\p{L}\p{N}_.-]{0,60})$/u.exec(before);
  if (!match) return null;
  return {
    trigger: match[2] as Trigger,
    start: caret - match[3].length - 1,
    query: match[3],
  };
}

/** Replaces the `@query` at `start…caret` with `@username `. */
export function applyMention(
  text: string,
  start: number,
  caret: number,
  username: string,
) {
  return applyReference(text, start, caret, "@" + username);
}

/** Replaces the reference typed at `start…caret` with `reference `. */
export function applyReference(
  text: string,
  start: number,
  caret: number,
  reference: string,
) {
  const insert = reference + " ";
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
  /** What replaces the typed reference: `@ada`, `#12`, `!3`. */
  insert: string;
  name: string;
  bot?: boolean;
  /** People get their avatar in the list. */
  user?: AvatarUser;
};

const PER_PAGE = 8;

/**
 * Issues (`#`) or merge requests (`!`) for a query: an exact iid when the
 * query is a number, then title matches (open ones first, like GitLab).
 */
async function references(
  project: number,
  trigger: "#" | "!",
  query: string,
): Promise<Candidate[]> {
  const path = { id: String(project) };
  const iid = /^\d{1,18}$/.test(query) ? Number(query) : undefined;
  const list =
    trigger === "#"
      ? read(
          api.GET("/api/v1/projects/{id}/issues", {
            params: {
              path,
              query: {
                state: "opened",
                search: iid === undefined ? query || undefined : undefined,
                per_page: PER_PAGE,
              },
            },
          }),
        )
      : read(
          api.GET("/api/v1/projects/{id}/merge_requests", {
            params: {
              path,
              query: {
                state: "opened",
                search: iid === undefined ? query || undefined : undefined,
                per_page: PER_PAGE,
              },
            },
          }),
        );
  const exact =
    iid === undefined
      ? Promise.resolve(undefined)
      : (trigger === "#"
          ? read(
              api.GET("/api/v1/projects/{id}/issues/{iid}", {
                params: { path: { ...path, iid } },
              }),
            )
          : read(
              api.GET("/api/v1/projects/{id}/merge_requests/{iid}", {
                params: { path: { ...path, iid } },
              }),
            )
        ).catch(() => undefined);
  const [found, items] = await Promise.all([exact, list]);
  const all = [...(found ? [found] : []), ...items];
  const seen = new Set<number>();
  return all
    .filter((item) => {
      if (seen.has(item.iid)) return false;
      seen.add(item.iid);
      return iid === undefined || String(item.iid).startsWith(query);
    })
    .slice(0, PER_PAGE)
    .map((item) => ({
      insert: trigger + String(item.iid),
      name: item.title,
    }));
}

const LIST_LABEL: Record<Trigger, string> = {
  "@": "Mention someone",
  "#": "Reference an issue",
  "!": "Reference a merge request",
};

/**
 * Autocomplete for the Markdown editor: `@` suggests project members, and
 * `@bigit-bot` when AI assist is available and the viewer may use it; `#`
 * suggests the project's open issues and `!` its open merge requests (by
 * number or title). The editor forwards its keydown events to
 * `handlers.current` first.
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
  const [state, setState] = useState<{
    trigger: Trigger;
    start: number;
    query: string;
  } | null>(null);
  const [active, setActive] = useState(0);
  const [dismissed, setDismissed] = useState<number>();
  const ai = useAiSettings(project);
  // `@bigit-bot` answers, reviews, implements or triages (docs/AI_AGENTS.md).
  const bot = (
    ["mention_answer", "mr_review", "implement_issue", "triage"] as const
  ).some((kind) => canStart(ai.data, project, kind));
  const query = state?.query ?? "";
  const trigger = state?.trigger ?? "@";
  const members = useQuery({
    queryKey: ["mentions", project.id, query],
    enabled: state !== null && trigger === "@",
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
  const items = useQuery({
    queryKey: ["references", project.id, trigger, query],
    enabled: state !== null && trigger !== "@",
    staleTime: 60_000,
    queryFn: () => references(project.id, trigger === "!" ? "!" : "#", query),
  });
  const lower = query.toLowerCase();
  const candidates: Candidate[] =
    trigger === "@"
      ? [
          ...(bot && BOT_USERNAME.startsWith(lower)
            ? [{ insert: "@" + BOT_USERNAME, name: "AI assistant", bot: true }]
            : []),
          ...(members.data ?? [])
            .filter((member) => member.username !== BOT_USERNAME)
            .map((member) => ({
              insert: "@" + member.username,
              name: member.name,
              user: member,
            })),
        ].slice(0, PER_PAGE)
      : (items.data ?? []);
  const open =
    state !== null && dismissed !== state.start && candidates.length > 0;
  const sync = useCallback(() => {
    const element = textarea.current;
    if (!element || document.activeElement !== element) {
      setState(null);
      return;
    }
    const next = referenceQuery(element.value, element.selectionStart);
    setState((current) =>
      current?.start === next?.start &&
      current?.query === next?.query &&
      current?.trigger === next?.trigger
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
      const result = applyReference(
        element.value,
        state.start,
        element.selectionStart,
        candidate.insert,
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
  // The text area keeps its textbox role (a textarea may not take another
  // role or aria-expanded); it points at the open list and its active option.
  useEffect(() => {
    const element = textarea.current;
    if (!element) return;
    element.setAttribute("aria-autocomplete", "list");
    if (open) {
      element.setAttribute("aria-controls", id);
      element.setAttribute(
        "aria-activedescendant",
        id + "-" + String(Math.min(active, candidates.length - 1)),
      );
    } else {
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
        aria-label={LIST_LABEL[trigger]}
        className="max-h-64 overflow-y-auto py-1"
      >
        {candidates.map((candidate, index) => (
          <li
            key={candidate.insert}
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
            {candidate.user && <UserAvatar user={candidate.user} size={20} />}
            <span className="font-medium">{candidate.insert}</span>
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
