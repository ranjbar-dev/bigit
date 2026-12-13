"use client";
import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import { SmilePlus } from "lucide-react";
import { toast } from "sonner";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { ApiFailure, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import { emoji, EMOJI } from "@/features/issues/model";

type Reaction = Models["Reaction"];
/** Reaction endpoints of one issue, merge request or note. */
export type ReactionsApi = {
  key: QueryKey;
  list: () => Promise<Reaction[]>;
  add: (name: string) => Promise<unknown>;
  remove: (name: string) => Promise<unknown>;
};

/** Groups reactions by emoji, keeping first-use order. */
export function summarize(reactions: Reaction[], me: number) {
  const groups = new Map<string, { users: string[]; mine: boolean }>();
  for (const reaction of reactions) {
    const group = groups.get(reaction.name) ?? { users: [], mine: false };
    group.users.push("@" + reaction.user.username);
    group.mine ||= reaction.user.id === me;
    groups.set(reaction.name, group);
  }
  return [...groups].map(([name, group]) => ({ name, ...group }));
}

type Me = Pick<Models["User"], "id" | "username" | "name" | "avatar_path">;

/** Reactions of one target, with an optimistic toggle that rolls back on failure. */
function useReactions(api: ReactionsApi, me: Me) {
  const client = useQueryClient();
  const reactions = useQuery({ queryKey: api.key, queryFn: api.list });
  const toggle = useMutation({
    mutationFn: ({ name, mine }: { name: string; mine: boolean }) =>
      mine ? api.remove(name) : api.add(name),
    onMutate: async ({ name, mine }) => {
      await client.cancelQueries({ queryKey: api.key });
      const previous = client.getQueryData<Reaction[]>(api.key);
      client.setQueryData<Reaction[]>(api.key, (list = []) =>
        mine
          ? list.filter((r) => !(r.name === name && r.user.id === me.id))
          : [
              ...list,
              {
                id: -Date.now(),
                name,
                created_at: new Date().toISOString(),
                user: me,
              },
            ],
      );
      return { previous };
    },
    onError: (error, _vars, context) => {
      // A duplicate (409) or already-removed (404) reaction is the state we wanted.
      if (
        error instanceof ApiFailure &&
        (error.status === 409 || error.status === 404)
      )
        return;
      client.setQueryData(api.key, context?.previous);
      toast.error("Your reaction couldn’t be saved. Try again.");
    },
    onSettled: () => client.invalidateQueries({ queryKey: api.key }),
  });
  return { groups: summarize(reactions.data ?? [], me.id), toggle };
}

/** Award emoji: toggle your own reaction optimistically, roll back on failure. */
export function ReactionBar({
  api,
  me,
  canReact,
  className,
  picker = true,
}: {
  api: ReactionsApi;
  me: Me;
  canReact: boolean;
  className?: string;
  /** Show the add-reaction menu at the end of the bar. */
  picker?: boolean;
}) {
  const { groups, toggle } = useReactions(api, me);
  if (!groups.length && !(canReact && picker)) return null;
  return (
    <div
      role="group"
      aria-label="Reactions"
      className={cn("flex flex-wrap items-center gap-1.5", className)}
    >
      {groups.map(({ name, users, mine }) => (
        <button
          key={name}
          type="button"
          aria-pressed={mine}
          disabled={!canReact}
          title={users.join(", ")}
          aria-label={
            emoji(name) +
            " " +
            String(users.length) +
            (users.length === 1 ? " reaction" : " reactions") +
            " by " +
            users.join(", ")
          }
          onClick={() => {
            toggle.mutate({ name, mine });
          }}
          className={cn(
            "inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-full border px-2.5 text-sm disabled:cursor-default",
            mine
              ? "border-indigo-400 bg-indigo-50 dark:border-indigo-400/60 dark:bg-indigo-400/10"
              : "border-line bg-panel hover:bg-zinc-100 dark:hover:bg-zinc-800",
          )}
        >
          <span aria-hidden>{emoji(name)}</span>
          <span className="text-xs font-medium">{users.length}</span>
        </button>
      ))}
      {canReact && picker && <ReactionPicker api={api} me={me} />}
    </div>
  );
}

/** The "Add reaction" menu on its own, e.g. in a comment header. */
export function ReactionPicker({ api, me }: { api: ReactionsApi; me: Me }) {
  const { groups, toggle } = useReactions(api, me);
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
          const mine = groups.some((g) => g.name === name && g.mine);
          return (
            <DropdownMenuItem
              key={name}
              aria-label={(mine ? "Remove " : "React with ") + name}
              className={cn(
                "justify-center px-0 text-lg",
                mine && "bg-indigo-50 dark:bg-indigo-400/10",
              )}
              onSelect={() => {
                toggle.mutate({ name, mine });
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
