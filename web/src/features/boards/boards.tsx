"use client";
import { useEffect, useMemo, useRef, useState } from "react";
import Link from "next/link";
import { usePathname, useRouter, useSearchParams } from "next/navigation";
import * as Dialog from "@radix-ui/react-dialog";
import {
  useInfiniteQuery,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import {
  closestCorners,
  DndContext,
  DragOverlay,
  MouseSensor,
  pointerWithin,
  TouchSensor,
  useDroppable,
  useSensor,
  useSensors,
  type CollisionDetection,
  type DragEndEvent,
  type DragOverEvent,
  type DragStartEvent,
} from "@dnd-kit/core";
import {
  SortableContext,
  useSortable,
  verticalListSortingStrategy,
} from "@dnd-kit/sortable";
import { CSS } from "@dnd-kit/utilities";
import {
  ArrowDownToLine,
  ArrowLeft,
  ArrowRight,
  ArrowUpToLine,
  CalendarDays,
  ChevronDown,
  ChevronDown as Down,
  ChevronUp,
  EyeOff,
  MessageSquare,
  Milestone as Flag,
  MoreHorizontal,
  Move,
  Plus,
  Settings2,
  SquareKanban,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Breadcrumbs, LabelChip, NotFound } from "@/features/issues/components";
import { FilterBar } from "@/features/issues/filters";
import {
  filterSearch,
  isNotFound,
  issueLink,
  parseFilters,
  readAll,
  type IssueFilters,
} from "@/features/issues/model";
import {
  useAssignable,
  useLabels,
  type Owner,
} from "@/features/issues/queries";
import { UserAvatar } from "@/features/profile/avatar";
import { Alert, Retry, Skeleton } from "@/features/shared/form";
import { useFormat } from "@/features/shared/format";
import { useHydrated } from "@/features/shared/hydrated";
import { useLiveUpdates } from "@/features/shared/events";
import { usePages } from "@/features/shared/pages";
import { Popover } from "@/features/ci/components";
import {
  Confirm,
  Empty,
  failureText,
  failureToast,
} from "@/features/content/ui";
import { api, read, type Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";
import {
  boardKeys,
  createBoard,
  createList,
  deleteBoard,
  deleteList,
  getBoard,
  getLists,
  listBoards,
  listIssues,
  moveList,
  updateBoard,
} from "./api";
import {
  flatten,
  listTitle,
  orderLists,
  referencePath,
  stepIndex,
  type Board,
  type BoardFilters,
  type BoardIssue,
  type BoardList,
  type Placement,
  type Step,
} from "./model";
import { useMoveCard } from "./move";

const boardHref = (owner: Owner, id?: number) =>
  "/" +
  owner.item.full_path +
  "/-/boards" +
  (id === undefined ? "" : "/" + String(id));

const editable = (owner: Owner) =>
  owner.item.access_level >= 20 &&
  !(owner.kind === "project" && owner.item.archived);

const cardId = (list: number, issue: number) =>
  "card:" + String(list) + ":" + String(issue);
const listId = (list: number) => "list:" + String(list);
function parseId(value: string | number) {
  const [kind, list, issue] = String(value).split(":");
  return { kind, list: Number(list), issue: Number(issue) };
}

/** Clicks right after a drag must not open the issue. */
let lastDrag = 0;

/** `/-/boards[/<id>]` for projects and groups (GitLab: Plan > Issue boards). */
export function BoardsPage({ owner, id }: { owner: Owner; id?: number }) {
  const router = useRouter();
  const boards = usePages<Board>(boardKeys.boards(owner), (query) =>
    listBoards(owner, query),
  );
  const first = boards.items.at(0)?.id;
  useEffect(() => {
    if (id === undefined && first !== undefined)
      router.replace(boardHref(owner, first));
  }, [id, first, owner, router]);
  const trail = [{ label: "Issue boards" }];
  if (id !== undefined)
    return <BoardLoader owner={owner} id={id} boards={boards.items} />;
  return (
    <div className="grid min-w-0 gap-5">
      <Breadcrumbs path={owner.item.full_path} trail={trail} />
      <h1 className="text-2xl font-semibold tracking-tight">Issue boards</h1>
      {boards.isPending || first !== undefined ? (
        <Skeleton />
      ) : boards.isError ? (
        isNotFound(boards.error) ? (
          <NotFound what="page" />
        ) : (
          <Retry error={boards.error} refetch={boards.refetch} />
        )
      ) : (
        <Empty
          icon={<SquareKanban className="text-accent" size={36} aria-hidden />}
          title="Plan and track work on an issue board"
        >
          <p className="max-w-md text-muted">
            Boards show issues as cards in lists: Open, one list per label, and
            Closed. Drag cards between lists to change their labels or to close
            them.
          </p>
          {editable(owner) ? (
            <CreateBoardForm owner={owner} />
          ) : (
            <p className="text-sm text-muted">
              Ask a member with at least the Reporter role to create a board.
            </p>
          )}
        </Empty>
      )}
    </div>
  );
}

function CreateBoardForm({
  owner,
  onDone,
}: {
  owner: Owner;
  onDone?: () => void;
}) {
  const router = useRouter();
  const client = useQueryClient();
  const hydrated = useHydrated();
  const [name, setName] = useState("Development");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <form
      method="post"
      aria-label="Create board"
      className="grid w-full max-w-sm gap-3 text-left"
      onSubmit={(event) => {
        event.preventDefault();
        const title = name.trim();
        if (!title) {
          setError("Enter a board name.");
          return;
        }
        setBusy(true);
        setError("");
        createBoard(owner, title)
          .then(async (board) => {
            await client.invalidateQueries({
              queryKey: boardKeys.boards(owner),
            });
            onDone?.();
            router.push(boardHref(owner, board.id));
          })
          .catch((failure: unknown) => {
            setError(failureText(failure));
          })
          .finally(() => {
            setBusy(false);
          });
      }}
    >
      <label className="grid gap-1.5">
        <span className="font-medium">Board name</span>
        <Input
          value={name}
          maxLength={255}
          required
          onChange={(event) => {
            setName(event.target.value);
          }}
        />
      </label>
      {error && <Alert>{error}</Alert>}
      <Button type="submit" disabled={busy || !hydrated}>
        {busy ? "Please wait…" : "Create board"}
      </Button>
    </form>
  );
}

function BoardLoader({
  owner,
  id,
  boards,
}: {
  owner: Owner;
  id: number;
  boards: Board[];
}) {
  const board = useQuery({
    queryKey: boardKeys.board(owner, id),
    queryFn: () => getBoard(owner, id),
  });
  if (board.isPending) return <Skeleton />;
  if (board.isError)
    return isNotFound(board.error) ? (
      <div className="grid gap-5">
        <Breadcrumbs
          path={owner.item.full_path}
          trail={[{ label: "Issue boards", href: boardHref(owner) }]}
        />
        <NotFound
          what="board"
          back={{ href: boardHref(owner), label: "Back to issue boards" }}
        />
      </div>
    ) : (
      <Retry error={board.error} refetch={board.refetch} />
    );
  return <BoardView owner={owner} board={board.data} boards={boards} />;
}

function toBoardFilters(filters: IssueFilters): BoardFilters {
  return {
    search: filters.search,
    author: filters.author,
    assignee: filters.assignee,
    labels: filters.labels,
    milestone: filters.milestone,
    confidential: filters.confidential,
  };
}

/** Milestones offered by the filter: the project's active ones (with group ones), or the group's. */
function useBoardMilestones(owner: Owner) {
  return useQuery({
    queryKey: ["milestones", owner.kind, owner.item.id, "board-filter"],
    queryFn: () =>
      readAll<Models["Milestone"]>((cursor) => {
        const path = { id: String(owner.item.id) };
        return owner.kind === "project"
          ? api.GET("/api/v1/projects/{id}/milestones", {
              params: {
                path,
                query: {
                  state: "active",
                  include_ancestors: true,
                  cursor,
                  per_page: 100,
                },
              },
            })
          : api.GET("/api/v1/groups/{id}/milestones", {
              params: { path, query: { cursor, per_page: 100 } },
            });
      }),
  });
}

function BoardView({
  owner,
  board,
  boards,
}: {
  owner: Owner;
  board: Board;
  boards: Board[];
}) {
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const client = useQueryClient();
  const issueFilters = parseFilters(new URLSearchParams(params.toString()));
  const filters = toBoardFilters(issueFilters);
  const canEdit = editable(owner);
  const lists = useQuery({
    queryKey: boardKeys.lists(owner, board.id, filters),
    queryFn: () => getLists(owner, board.id, filters),
  });
  const labels = useLabels(owner);
  const project = owner.kind === "project" ? owner.item : undefined;
  const milestones = useBoardMilestones(owner);
  const people = useAssignable(
    project ?? ({ id: 0 } as Models["Project"]),
    !!project,
  );
  const shown = useMemo(
    () => orderLists(lists.data ?? [], board),
    [lists.data, board],
  );
  const dragging = useRef(false);
  const stale = useRef(false);
  useLiveUpdates(["board:" + String(board.id)], () => {
    if (dragging.current) {
      stale.current = true;
      return;
    }
    void client.invalidateQueries({
      queryKey: boardKeys.board(owner, board.id),
    });
  });
  const move = useMoveCard({ owner, board: board.id, filters, lists: shown });
  const [announcement, setAnnouncement] = useState("");
  const [active, setActive] = useState<{ issue: BoardIssue; list: number }>();
  const [overList, setOverList] = useState<number>();
  const sensors = useSensors(
    useSensor(MouseSensor, { activationConstraint: { distance: 6 } }),
    useSensor(TouchSensor, {
      activationConstraint: { delay: 250, tolerance: 8 },
    }),
  );
  async function run(issue: number, placement: Placement, focus = false) {
    const result = await move(issue, placement);
    if (result.message) setAnnouncement(result.message);
    if (focus && result.status === "moved")
      requestAnimationFrame(() => {
        document
          .querySelector<HTMLButtonElement>(
            '[data-move-trigger="' +
              String(placement.to) +
              ":" +
              String(issue) +
              '"]',
          )
          ?.focus();
      });
  }
  function items(list: number) {
    return flatten(
      client.getQueryData(boardKeys.issues(owner, board.id, list, filters)),
    );
  }
  function end(event: DragEndEvent) {
    dragging.current = false;
    lastDrag = Date.now();
    setActive(undefined);
    setOverList(undefined);
    if (stale.current) {
      stale.current = false;
      void client.invalidateQueries({
        queryKey: boardKeys.board(owner, board.id),
      });
    }
    const { active: dragged, over } = event;
    if (!over) return;
    const from = parseId(dragged.id);
    const target = parseId(over.id);
    const to = target.list;
    if (!Number.isFinite(to)) return;
    const targetItems = items(to);
    let index = targetItems.length;
    if (target.kind === "card") {
      const at = targetItems.findIndex((card) => card.id === target.issue);
      if (at >= 0) {
        if (from.list === to) index = at;
        else {
          const rect = dragged.rect.current.translated;
          const below =
            !!rect &&
            rect.top + rect.height / 2 > over.rect.top + over.rect.height / 2;
          index = at + (below ? 1 : 0);
        }
      }
    } else if (from.list === to) index = Math.max(0, targetItems.length - 1);
    void run(from.issue, { from: from.list, to, index });
  }
  const collision: CollisionDetection = (args) => {
    const hits = pointerWithin(args);
    const cards = hits.filter((hit) => String(hit.id).startsWith("card:"));
    if (cards.length) return cards;
    return hits.length ? hits : closestCorners(args);
  };
  const go = (next: IssueFilters) => {
    router.push(pathname + filterSearch({ ...next, state: "opened" }), {
      scroll: false,
    });
  };
  return (
    <div className="grid min-w-0 grid-cols-[minmax(0,1fr)] gap-4">
      <Breadcrumbs
        path={owner.item.full_path}
        trail={[
          { label: "Issue boards", href: boardHref(owner) },
          { label: board.name },
        ]}
      />
      <div className="flex flex-wrap items-center gap-2">
        <h1 className="sr-only">Issue boards</h1>
        <BoardSwitcher owner={owner} board={board} boards={boards} />
        <div className="ml-auto flex flex-wrap gap-2">
          {canEdit && (
            <AddList
              owner={owner}
              board={board}
              labels={labels.data ?? []}
              lists={lists.data ?? []}
            />
          )}
          {canEdit && <EditBoard owner={owner} board={board} />}
        </div>
      </div>
      <FilterBar
        filters={issueFilters}
        onChange={go}
        sortable={false}
        choices={{
          labels: labels.data ?? [],
          milestones: (milestones.data ?? []).map((m) => m.title),
          people: (people.data ?? []).map((p) => p.username),
        }}
      />
      <p aria-live="polite" role="status" className="sr-only">
        {announcement}
      </p>
      {lists.isPending ? (
        <Skeleton />
      ) : lists.isError ? (
        <Retry error={lists.error} refetch={lists.refetch} />
      ) : (
        <DndContext
          sensors={sensors}
          collisionDetection={collision}
          onDragStart={(event: DragStartEvent) => {
            const { list, issue } = parseId(event.active.id);
            const card = items(list).find((item) => item.id === issue);
            dragging.current = true;
            if (card) setActive({ issue: card, list });
          }}
          onDragOver={(event: DragOverEvent) => {
            setOverList(event.over ? parseId(event.over.id).list : undefined);
          }}
          onDragCancel={() => {
            dragging.current = false;
            lastDrag = Date.now();
            setActive(undefined);
            setOverList(undefined);
          }}
          onDragEnd={end}
          accessibility={{
            screenReaderInstructions: {
              draggable:
                "Use the Move menu of a card to move it with the keyboard.",
            },
          }}
        >
          <div
            role="list"
            aria-label={board.name + " lists"}
            className="relative -mx-1 flex snap-x snap-mandatory gap-3 overflow-x-auto px-1 pb-3 sm:snap-none"
          >
            {shown.map((list, index) => (
              <Column
                key={list.id}
                owner={owner}
                board={board}
                list={list}
                lists={shown}
                labelLists={shown.filter((l) => l.list_type === "label")}
                position={index}
                filters={filters}
                canEdit={canEdit}
                highlighted={overList === list.id && active?.list !== list.id}
                onMove={(issue, placement) => {
                  void run(issue, placement, true);
                }}
              />
            ))}
          </div>
          <DragOverlay>
            {active && (
              <CardBody
                issue={active.issue}
                group={owner.kind === "group"}
                className="rotate-1 shadow-lg"
              />
            )}
          </DragOverlay>
        </DndContext>
      )}
    </div>
  );
}

function BoardSwitcher({
  owner,
  board,
  boards,
}: {
  owner: Owner;
  board: Board;
  boards: Board[];
}) {
  const [creating, setCreating] = useState(false);
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger asChild>
          <Button variant="outline" aria-label={"Switch board: " + board.name}>
            <SquareKanban />
            <span className="max-w-56 truncate">{board.name}</span>
            <ChevronDown />
          </Button>
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start">
          <DropdownMenuLabel className="text-muted">
            Switch board
          </DropdownMenuLabel>
          {boards.map((item) => (
            <DropdownMenuItem key={item.id} asChild>
              <Link
                href={boardHref(owner, item.id)}
                aria-current={item.id === board.id ? "page" : undefined}
                className={cn(item.id === board.id && "font-semibold")}
              >
                {item.name}
              </Link>
            </DropdownMenuItem>
          ))}
          {editable(owner) && (
            <>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                onSelect={() => {
                  setCreating(true);
                }}
              >
                <Plus />
                Create new board
              </DropdownMenuItem>
            </>
          )}
        </DropdownMenuContent>
      </DropdownMenu>
      <Dialog.Root open={creating} onOpenChange={setCreating}>
        <Dialog.Portal>
          <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
          <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid w-[min(94vw,26rem)] -translate-x-1/2 -translate-y-1/2 gap-4 rounded-xl border border-line bg-panel p-6 shadow-xl">
            <div className="flex items-center justify-between">
              <Dialog.Title className="text-lg font-semibold">
                Create new board
              </Dialog.Title>
              <Dialog.Close aria-label="Close" className="text-muted">
                <X size={18} />
              </Dialog.Close>
            </div>
            <Dialog.Description className="text-muted">
              A board starts with the Open and Closed lists.
            </Dialog.Description>
            <CreateBoardForm
              owner={owner}
              onDone={() => {
                setCreating(false);
              }}
            />
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
    </>
  );
}

function EditBoard({ owner, board }: { owner: Owner; board: Board }) {
  const router = useRouter();
  const client = useQueryClient();
  const hydrated = useHydrated();
  const [open, setOpen] = useState(false);
  const [name, setName] = useState(board.name);
  const [hideBacklog, setHideBacklog] = useState(board.hide_backlog_list);
  const [hideClosed, setHideClosed] = useState(board.hide_closed_list);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  return (
    <Dialog.Root
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (next) {
          setName(board.name);
          setHideBacklog(board.hide_backlog_list);
          setHideClosed(board.hide_closed_list);
          setError("");
        }
      }}
    >
      <Dialog.Trigger asChild>
        <Button variant="outline">
          <Settings2 />
          Edit board
        </Button>
      </Dialog.Trigger>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-40 bg-black/40" />
        <Dialog.Content className="fixed top-1/2 left-1/2 z-50 grid max-h-[90dvh] w-[min(94vw,28rem)] -translate-x-1/2 -translate-y-1/2 gap-4 overflow-auto rounded-xl border border-line bg-panel p-6 shadow-xl">
          <div className="flex items-center justify-between">
            <Dialog.Title className="text-lg font-semibold">
              Edit board
            </Dialog.Title>
            <Dialog.Close aria-label="Close" className="text-muted">
              <X size={18} />
            </Dialog.Close>
          </div>
          <Dialog.Description className="sr-only">
            Rename the board, choose its lists, or delete it.
          </Dialog.Description>
          <form
            method="post"
            className="grid gap-4"
            onSubmit={(event) => {
              event.preventDefault();
              const title = name.trim();
              if (!title) {
                setError("Enter a board name.");
                return;
              }
              setBusy(true);
              setError("");
              updateBoard(owner, board.id, {
                name: title,
                hide_backlog_list: hideBacklog,
                hide_closed_list: hideClosed,
              })
                .then(async (updated) => {
                  client.setQueryData(
                    boardKeys.board(owner, board.id),
                    updated,
                  );
                  await client.invalidateQueries({
                    queryKey: boardKeys.boards(owner),
                  });
                  setOpen(false);
                  toast.success("Board saved.");
                })
                .catch((failure: unknown) => {
                  setError(failureText(failure));
                })
                .finally(() => {
                  setBusy(false);
                });
            }}
          >
            <label className="grid gap-1.5">
              <span className="font-medium">Board name</span>
              <Input
                value={name}
                required
                maxLength={255}
                onChange={(event) => {
                  setName(event.target.value);
                }}
              />
            </label>
            <fieldset className="grid gap-2">
              <legend className="mb-1 font-medium">Lists</legend>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  className="size-4 accent-indigo-600"
                  checked={!hideBacklog}
                  onChange={(event) => {
                    setHideBacklog(!event.target.checked);
                  }}
                />
                Show the Open list
              </label>
              <label className="flex items-center gap-2">
                <input
                  type="checkbox"
                  className="size-4 accent-indigo-600"
                  checked={!hideClosed}
                  onChange={(event) => {
                    setHideClosed(!event.target.checked);
                  }}
                />
                Show the Closed list
              </label>
            </fieldset>
            {error && <Alert>{error}</Alert>}
            <Button type="submit" disabled={busy || !hydrated}>
              {busy ? "Please wait…" : "Save changes"}
            </Button>
          </form>
          <div className="grid gap-2 border-t border-line pt-4">
            <Confirm
              trigger={
                <Button
                  variant="outline"
                  className="text-red-700 dark:text-red-300"
                >
                  Delete board
                </Button>
              }
              title="Delete board?"
              description={
                "The board “" +
                board.name +
                "” and its lists are deleted. Issues and labels are kept."
              }
              confirm="Delete board"
              onConfirm={async () => {
                await deleteBoard(owner, board.id);
                await client.invalidateQueries({
                  queryKey: boardKeys.boards(owner),
                });
                setOpen(false);
                toast.success("Board deleted.");
                router.push(boardHref(owner));
              }}
            />
          </div>
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

function AddList({
  owner,
  board,
  labels,
  lists,
}: {
  owner: Owner;
  board: Board;
  labels: Models["Label"][];
  lists: BoardList[];
}) {
  const client = useQueryClient();
  const [search, setSearch] = useState("");
  const [busy, setBusy] = useState(false);
  const used = new Set(lists.map((list) => list.label?.id));
  const available = labels.filter(
    (label) =>
      !used.has(label.id) &&
      label.name.toLowerCase().includes(search.trim().toLowerCase()),
  );
  return (
    <Popover
      label="Add list"
      align="end"
      trigger={(props) => (
        <Button {...props}>
          <Plus />
          Add list
        </Button>
      )}
    >
      <div className="grid gap-2 p-1.5">
        <p className="text-xs text-muted">
          Choose a label: issues with it appear in the new list.
        </p>
        <Input
          aria-label="Search labels"
          placeholder="Search labels"
          value={search}
          onChange={(event) => {
            setSearch(event.target.value);
          }}
        />
        <ul
          className="grid max-h-64 gap-0.5 overflow-y-auto"
          aria-label="Labels"
        >
          {available.map((label) => (
            <li key={label.id}>
              <button
                type="button"
                disabled={busy}
                className="flex w-full cursor-pointer items-center rounded-md p-1.5 text-left hover:bg-zinc-100 disabled:opacity-60 dark:hover:bg-zinc-800"
                onClick={() => {
                  setBusy(true);
                  createList(owner, board.id, label.id)
                    .then(() =>
                      client.invalidateQueries({
                        queryKey: boardKeys.board(owner, board.id),
                      }),
                    )
                    .then(() => {
                      toast.success("List “" + label.name + "” added.");
                    })
                    .catch((failure: unknown) => {
                      failureToast(failure, "This label already has a list.");
                    })
                    .finally(() => {
                      setBusy(false);
                    });
                }}
              >
                <span className="sr-only">Add list for label </span>
                <LabelChip label={label} />
              </button>
            </li>
          ))}
          {!available.length && (
            <li className="p-1.5 text-muted">
              {labels.length
                ? "Every matching label already has a list."
                : "This " + owner.kind + " has no labels yet."}
            </li>
          )}
        </ul>
      </div>
    </Popover>
  );
}

function Column({
  owner,
  board,
  list,
  lists,
  labelLists,
  position,
  filters,
  canEdit,
  highlighted,
  onMove,
}: {
  owner: Owner;
  board: Board;
  list: BoardList;
  lists: BoardList[];
  labelLists: BoardList[];
  position: number;
  filters: BoardFilters;
  canEdit: boolean;
  highlighted: boolean;
  onMove: (issue: number, placement: Placement) => void;
}) {
  const client = useQueryClient();
  const format = useFormat();
  const query = useInfiniteQuery({
    queryKey: boardKeys.issues(owner, board.id, list.id, filters),
    initialPageParam: undefined as string | undefined,
    queryFn: ({ pageParam }) =>
      listIssues(owner, board.id, list.id, filters, pageParam),
    getNextPageParam: (page) => page.next,
  });
  const issues = flatten(query.data);
  const { setNodeRef } = useDroppable({ id: listId(list.id) });
  const [creating, setCreating] = useState(false);
  const [removing, setRemoving] = useState(false);
  const title = listTitle(list);
  const headingId = "board-list-" + String(list.id);
  const labelIndex = labelLists.findIndex((l) => l.id === list.id);
  async function shift(by: number) {
    const target =
      labelIndex + by >= 0 ? labelLists.at(labelIndex + by) : undefined;
    if (!target || list.position == null || target.position == null) return;
    try {
      await moveList(owner, board.id, list.id, target.position);
      await client.invalidateQueries({
        queryKey: boardKeys.board(owner, board.id),
      });
    } catch (failure) {
      failureToast(failure);
    }
  }
  return (
    <section
      role="listitem"
      aria-labelledby={headingId}
      data-testid="board-list"
      className={cn(
        "flex max-h-[calc(100dvh-14rem)] min-h-72 w-[85vw] max-w-80 shrink-0 snap-start flex-col rounded-xl border bg-zinc-50 sm:w-80 dark:bg-zinc-900/60",
        highlighted ? "border-accent ring-2 ring-accent/40" : "border-line",
      )}
    >
      <header className="flex items-center gap-2 border-b border-line p-2.5">
        <h2 id={headingId} className="flex min-w-0 flex-1 items-center gap-2">
          {list.list_type === "label" && list.label ? (
            <LabelChip label={list.label} />
          ) : (
            <span className="truncate font-semibold">{title}</span>
          )}
          <span className="sr-only">list</span>
        </h2>
        <span
          className="rounded-full bg-zinc-200 px-2 text-xs font-medium dark:bg-zinc-800"
          title={format.number(list.issues_count) + " issues"}
        >
          {format.number(list.issues_count)}
          <span className="sr-only"> issues</span>
        </span>
        {canEdit && list.list_type !== "closed" && (
          <Button
            variant="ghost"
            size="icon"
            className="size-8"
            aria-label={"New issue in " + title}
            aria-expanded={creating}
            onClick={() => {
              setCreating(!creating);
            }}
          >
            <Plus />
          </Button>
        )}
        {canEdit && list.list_type === "label" && (
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button
                variant="ghost"
                size="icon"
                className="size-8"
                aria-label={"List actions for " + title}
              >
                <MoreHorizontal />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem
                disabled={labelIndex <= 0}
                onSelect={() => {
                  void shift(-1);
                }}
              >
                <ArrowLeft />
                Move list left
              </DropdownMenuItem>
              <DropdownMenuItem
                disabled={labelIndex >= labelLists.length - 1}
                onSelect={() => {
                  void shift(1);
                }}
              >
                <ArrowRight />
                Move list right
              </DropdownMenuItem>
              <DropdownMenuSeparator />
              <DropdownMenuItem
                onSelect={() => {
                  setRemoving(true);
                }}
              >
                <X />
                Remove list
              </DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
      </header>
      {removing && (
        <div
          role="alertdialog"
          aria-label={"Remove list " + title}
          className="grid gap-2 border-b border-line p-2.5 text-sm"
        >
          <p>Remove the {title} list? Its issues keep their label.</p>
          <div className="flex gap-2">
            <Button
              className="h-8 bg-red-600 hover:bg-red-700"
              onClick={() => {
                deleteList(owner, board.id, list.id)
                  .then(() =>
                    client.invalidateQueries({
                      queryKey: boardKeys.board(owner, board.id),
                    }),
                  )
                  .catch((failure: unknown) => {
                    failureToast(failure);
                  })
                  .finally(() => {
                    setRemoving(false);
                  });
              }}
            >
              Remove list
            </Button>
            <Button
              variant="outline"
              className="h-8"
              onClick={() => {
                setRemoving(false);
              }}
            >
              Cancel
            </Button>
          </div>
        </div>
      )}
      {creating && (
        <NewIssueForm
          owner={owner}
          list={list}
          onDone={() => {
            setCreating(false);
            void client.invalidateQueries({
              queryKey: boardKeys.board(owner, board.id),
            });
          }}
        />
      )}
      <SortableContext
        id={listId(list.id)}
        items={issues.map((issue) => cardId(list.id, issue.id))}
        strategy={verticalListSortingStrategy}
      >
        <ul
          ref={setNodeRef}
          aria-label={title + " issues"}
          aria-busy={query.isFetching}
          className="grid min-h-24 flex-1 content-start gap-2 overflow-y-auto p-2"
        >
          {query.isPending ? (
            <li className="grid gap-2" role="status">
              <span className="sr-only">Loading issues</span>
              <span className="h-20 rounded-lg bg-zinc-200 motion-safe:animate-pulse dark:bg-zinc-800" />
              <span className="h-20 rounded-lg bg-zinc-200 motion-safe:animate-pulse dark:bg-zinc-800" />
            </li>
          ) : query.isError ? (
            <li>
              <Retry error={query.error} refetch={query.refetch} />
            </li>
          ) : issues.length ? (
            issues.map((issue, index) => (
              <Card
                key={issue.id}
                issue={issue}
                list={list}
                lists={lists}
                index={index}
                length={issues.length}
                group={owner.kind === "group"}
                canMove={canEdit}
                onMove={onMove}
              />
            ))
          ) : (
            <li className="p-3 text-center text-sm text-muted">No issues</li>
          )}
        </ul>
      </SortableContext>
      {query.hasNextPage && (
        <div className="border-t border-line p-2">
          <Button
            variant="outline"
            className="h-8 w-full"
            disabled={query.isFetchingNextPage}
            onClick={() => {
              void query.fetchNextPage();
            }}
          >
            {query.isFetchingNextPage ? "Loading…" : "Load more issues"}
          </Button>
        </div>
      )}
      <span className="sr-only">{"List " + String(position + 1)}</span>
    </section>
  );
}

export function Card({
  issue,
  list,
  lists,
  index,
  length,
  group,
  canMove,
  onMove,
}: {
  issue: BoardIssue;
  list: BoardList;
  lists: BoardList[];
  index: number;
  length: number;
  group: boolean;
  canMove: boolean;
  onMove: (issue: number, placement: Placement) => void;
}) {
  const sortable = useSortable({
    id: cardId(list.id, issue.id),
    disabled: !canMove,
  });
  const style = {
    transform: CSS.Translate.toString(sortable.transform),
    transition: sortable.transition,
  };
  const step = (kind: Step) => {
    onMove(issue.id, {
      from: list.id,
      to: list.id,
      index: stepIndex(kind, index, length),
    });
  };
  return (
    <li
      ref={sortable.setNodeRef}
      style={style}
      {...(canMove ? sortable.listeners : {})}
      data-testid="board-card"
      data-issue={issue.iid}
      className={cn(
        "touch-manipulation",
        sortable.isDragging && "opacity-40",
        canMove && "cursor-grab active:cursor-grabbing",
      )}
    >
      <CardBody
        issue={issue}
        group={group}
        menu={
          canMove && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon"
                  className="size-7 shrink-0"
                  data-move-trigger={String(list.id) + ":" + String(issue.id)}
                  aria-label={"Move issue " + issue.reference}
                  onPointerDown={(event) => {
                    event.stopPropagation();
                  }}
                  onMouseDown={(event) => {
                    event.stopPropagation();
                  }}
                  onTouchStart={(event) => {
                    event.stopPropagation();
                  }}
                >
                  <Move />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent
                align="end"
                onCloseAutoFocus={(event) => {
                  event.preventDefault();
                }}
              >
                <DropdownMenuItem
                  disabled={index === 0}
                  onSelect={() => {
                    step("top");
                  }}
                >
                  <ArrowUpToLine />
                  Move to top
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={index === 0}
                  onSelect={() => {
                    step("up");
                  }}
                >
                  <ChevronUp />
                  Move up
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={index >= length - 1}
                  onSelect={() => {
                    step("down");
                  }}
                >
                  <Down />
                  Move down
                </DropdownMenuItem>
                <DropdownMenuItem
                  disabled={index >= length - 1}
                  onSelect={() => {
                    step("bottom");
                  }}
                >
                  <ArrowDownToLine />
                  Move to bottom
                </DropdownMenuItem>
                {lists.length > 1 && <DropdownMenuSeparator />}
                {lists.length > 1 && (
                  <DropdownMenuLabel className="text-xs text-muted">
                    Move to list
                  </DropdownMenuLabel>
                )}
                {lists
                  .filter((other) => other.id !== list.id)
                  .map((other) => (
                    <DropdownMenuItem
                      key={other.id}
                      onSelect={() => {
                        onMove(issue.id, {
                          from: list.id,
                          to: other.id,
                          index: 0,
                        });
                      }}
                    >
                      <ArrowRight />
                      {listTitle(other)}
                    </DropdownMenuItem>
                  ))}
              </DropdownMenuContent>
            </DropdownMenu>
          )
        }
      />
    </li>
  );
}

function CardBody({
  issue,
  group,
  menu,
  className,
}: {
  issue: BoardIssue;
  group: boolean;
  menu?: React.ReactNode;
  className?: string;
}) {
  const format = useFormat();
  const path = referencePath(issue.reference);
  const today = new Date().toISOString().slice(0, 10);
  const overdue =
    issue.state === "opened" && !!issue.due_date && issue.due_date < today;
  return (
    <article
      className={cn(
        "grid gap-2 rounded-lg border border-line bg-panel p-3 shadow-xs",
        className,
      )}
    >
      <div className="flex items-start gap-2">
        {issue.confidential && (
          <span
            title="Confidential"
            className="mt-0.5 text-amber-700 dark:text-amber-300"
          >
            <EyeOff size={15} aria-hidden />
            <span className="sr-only">Confidential</span>
          </span>
        )}
        <Link
          href={issueLink({ full_path: path }, issue.iid)}
          className="min-w-0 flex-1 font-medium wrap-anywhere hover:text-accent hover:underline"
          onClick={(event) => {
            if (Date.now() - lastDrag < 300) event.preventDefault();
          }}
        >
          {issue.title}
        </Link>
        {menu}
      </div>
      {issue.labels.length > 0 && (
        <ul aria-label="Labels" className="flex flex-wrap gap-1">
          {issue.labels.map((label) => (
            <li key={label.id} className="min-w-0">
              <LabelChip label={label} />
            </li>
          ))}
        </ul>
      )}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted">
        <span className="wrap-anywhere">
          {group ? issue.reference : "#" + String(issue.iid)}
        </span>
        {issue.state === "closed" && <span>Closed</span>}
        {issue.milestone && (
          <span className="inline-flex items-center gap-1">
            <Flag size={13} aria-hidden />
            <span className="sr-only">Milestone:</span>
            {issue.milestone.title}
          </span>
        )}
        {issue.due_date && (
          <span
            className={cn(
              "inline-flex items-center gap-1",
              overdue && "font-medium text-red-700 dark:text-red-300",
            )}
          >
            <CalendarDays size={13} aria-hidden />
            <span className="sr-only">Due date:</span>
            {format.date(issue.due_date)}
            {overdue && " (past due)"}
          </span>
        )}
        {issue.user_notes_count > 0 && (
          <span className="inline-flex items-center gap-1" title="Comments">
            <MessageSquare size={13} aria-hidden />
            {issue.user_notes_count}
            <span className="sr-only">comments</span>
          </span>
        )}
        {issue.assignees.length > 0 && (
          <span
            className="ml-auto flex -space-x-1.5"
            title={issue.assignees.map((a) => a.name).join(", ")}
          >
            {issue.assignees.slice(0, 3).map((person) => (
              <UserAvatar
                key={person.id}
                user={person}
                size={20}
                className="ring-2 ring-panel"
              />
            ))}
            <span className="sr-only">
              Assigned to {issue.assignees.map((a) => a.name).join(", ")}
            </span>
          </span>
        )}
      </div>
    </article>
  );
}

/** "New issue" at the top of a list; it gets the list's label (Closed has none). */
function NewIssueForm({
  owner,
  list,
  onDone,
}: {
  owner: Owner;
  list: BoardList;
  onDone: () => void;
}) {
  const hydrated = useHydrated();
  const [title, setTitle] = useState("");
  const [project, setProject] = useState(
    owner.kind === "project" ? String(owner.item.id) : "",
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const projects = useQuery({
    queryKey: ["projects", "in-group", owner.item.id],
    enabled: owner.kind === "group",
    queryFn: async () =>
      (
        await readAll<Models["Project"]>((cursor) =>
          api.GET("/api/v1/projects", {
            params: { query: { cursor, per_page: 100 } },
          }),
        )
      ).filter(
        (item) =>
          item.full_path.startsWith(owner.item.full_path + "/") &&
          !item.archived,
      ),
  });
  return (
    <form
      method="post"
      aria-label={"New issue in " + listTitle(list)}
      className="grid gap-2 border-b border-line p-2.5"
      onSubmit={(event) => {
        event.preventDefault();
        const text = title.trim();
        if (!text || !project) {
          setError(text ? "Choose a project." : "Enter a title.");
          return;
        }
        setBusy(true);
        setError("");
        read(
          api.POST("/api/v1/projects/{id}/issues", {
            params: { path: { id: project } },
            body: {
              title: text,
              labels:
                list.list_type === "label" && list.label
                  ? [list.label.name]
                  : undefined,
            },
          }),
        )
          .then(() => {
            setTitle("");
            onDone();
          })
          .catch((failure: unknown) => {
            setError(failureText(failure));
          })
          .finally(() => {
            setBusy(false);
          });
      }}
    >
      <label className="grid gap-1">
        <span className="text-sm font-medium">Title</span>
        <Input
          value={title}
          autoFocus
          maxLength={255}
          onChange={(event) => {
            setTitle(event.target.value);
          }}
        />
      </label>
      {owner.kind === "group" && (
        <label className="grid gap-1">
          <span className="text-sm font-medium">Project</span>
          <Select
            value={project}
            onChange={(event) => {
              setProject(event.target.value);
            }}
          >
            <option value="">Select a project</option>
            {(projects.data ?? []).map((item) => (
              <option key={item.id} value={item.id}>
                {item.full_path}
              </option>
            ))}
          </Select>
        </label>
      )}
      {error && <Alert>{error}</Alert>}
      <div className="flex gap-2">
        <Button type="submit" className="h-8" disabled={busy || !hydrated}>
          {busy ? "Creating…" : "Create issue"}
        </Button>
        <Button type="button" variant="ghost" className="h-8" onClick={onDone}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
