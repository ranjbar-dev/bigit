"use client";
import { useState } from "react";
import { useQueryClient, type QueryKey } from "@tanstack/react-query";
import { SmilePlus } from "lucide-react";
import { toast } from "sonner";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ApiFailure, type Models } from "@/lib/api/client";
import { describeFailure } from "@/features/shared/form";
import { cn } from "@/lib/utils";
import { emoji, EMOJI } from "@/features/issues/model";

type Award = Models["AwardEmoji"];
/**
 * Reaction endpoints of one issue, merge request or note. `key` is the query
 * whose `award_emoji` summary shows them; it is refetched after a change.
 */
export type ReactionsApi = {
  key: QueryKey;
  add: (name: string) => Promise<unknown>;
  remove: (name: string) => Promise<unknown>;
};

/**
 * The server's `award_emoji` summary with your pending toggles applied, so a
 * click shows at once and rolls back if the server refuses it.
 */
export function useReactions(api: ReactionsApi, summary: Award[]) {
  const client = useQueryClient();
  const [pending, setPending] = useState<Record<string, boolean>>({});
  const groups = summary.map((award) => ({ ...award }));
  for (const [name, mine] of Object.entries(pending)) {
    const group = groups.find((g) => g.name === name);
    if (!group) {
      if (mine) groups.push({ name, count: 1, user_reacted: true });
    } else if (group.user_reacted !== mine) {
      group.count += mine ? 1 : -1;
      group.user_reacted = mine;
    }
  }
  const settle = (name: string) => {
    setPending((current) => {
      const rest = { ...current };
      // eslint-disable-next-line @typescript-eslint/no-dynamic-delete -- a keyed overlay
      delete rest[name];
      return rest;
    });
  };
  function toggle(name: string, mine: boolean) {
    if (name in pending) return;
    setPending((current) => ({ ...current, [name]: !mine }));
    void (mine ? api.remove(name) : api.add(name))
      .catch((error: unknown) => {
        // A duplicate (409) or already-removed (404) reaction is the state we wanted.
        if (
          error instanceof ApiFailure &&
          (error.status === 409 || error.status === 404)
        )
          return;
        toast.error(
          "Your reaction couldn’t be saved. " + describeFailure(error),
        );
      })
      .then(() => client.invalidateQueries({ queryKey: api.key }))
      .finally(() => {
        settle(name);
      });
  }
  return { groups: groups.filter((g) => g.count > 0), toggle };
}
export type Reactions = ReturnType<typeof useReactions>;

/** Award emoji: toggle your own reaction optimistically, roll back on failure. */
export function ReactionBar({
  reactions,
  canReact,
  className,
  picker = true,
}: {
  /** From `useReactions`, shared with a `ReactionPicker` elsewhere. */
  reactions: Reactions;
  canReact: boolean;
  className?: string;
  /** Show the add-reaction menu at the end of the bar. */
  picker?: boolean;
}) {
  const { groups, toggle } = reactions;
  if (!groups.length && !(canReact && picker)) return null;
  return (
    <div
      role="group"
      aria-label="Reactions"
      className={cn("flex flex-wrap items-center gap-1.5", className)}
    >
      {groups.map(({ name, count, user_reacted: mine }) => (
        <button
          key={name}
          type="button"
          aria-pressed={mine}
          disabled={!canReact}
          title={":" + name + ":" + (mine ? " (you reacted)" : "")}
          aria-label={
            emoji(name) +
            " " +
            String(count) +
            (count === 1 ? " reaction" : " reactions") +
            (mine ? ", including yours" : "")
          }
          onClick={() => {
            toggle(name, mine);
          }}
          className={cn(
            "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-full border px-2.5 text-sm disabled:cursor-default",
            mine
              ? "border-indigo-400 bg-indigo-50 dark:border-indigo-400/60 dark:bg-indigo-400/10"
              : "border-line bg-panel hover:bg-zinc-100 dark:hover:bg-zinc-800",
          )}
        >
          <span aria-hidden>{emoji(name)}</span>
          <span className="text-xs font-medium">{count}</span>
        </button>
      ))}
      {canReact && picker && <ReactionPicker reactions={reactions} />}
    </div>
  );
}

/** The "Add reaction" menu on its own, e.g. in a comment header. */
export function ReactionPicker({
  reactions: { groups, toggle },
}: {
  reactions: Reactions;
}) {
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger
        aria-label="Add reaction"
        title="Add reaction"
        className="grid size-8 cursor-pointer place-items-center rounded-full border border-line bg-panel text-muted hover:bg-zinc-100 hover:text-zinc-950 data-[state=open]:bg-zinc-100 dark:hover:bg-zinc-800 dark:hover:text-zinc-50 dark:data-[state=open]:bg-zinc-800"
      >
        <SmilePlus size={16} />
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="start"
        className="grid min-w-0 grid-cols-4 gap-1"
      >
        {Object.keys(EMOJI).map((name) => {
          const mine = groups.some((g) => g.name === name && g.user_reacted);
          return (
            <DropdownMenuItem
              key={name}
              aria-label={(mine ? "Remove " : "React with ") + name}
              className={cn(
                "justify-center px-0 text-lg",
                mine && "bg-indigo-50 dark:bg-indigo-400/10",
              )}
              onSelect={() => {
                toggle(name, mine);
              }}
            >
              {emoji(name)}
            </DropdownMenuItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
