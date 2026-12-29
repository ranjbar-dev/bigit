"use client";
import type { ReactNode } from "react";
import Link from "next/link";
import {
  CheckCheck,
  CircleCheck,
  CircleDot,
  GitCommitHorizontal,
  GitMerge,
  GitPullRequest,
  GitPullRequestClosed,
  MessageSquare,
  RotateCcw,
  Tag,
  Trash2,
  type LucideIcon,
} from "lucide-react";
import type { Models } from "@/lib/api/client";
import { link } from "@/features/repository/model";
import { TimeAgo } from "@/features/issues/components";

type Event = Models["ActivityEvent"];
type Ref = Models["ActivityRef"];

const short = (sha: string) => sha.slice(0, 8);
const accent = "text-accent hover:underline";

function ProjectName({ project }: { project: Event["project"] }) {
  const parts = project.full_path.split("/");
  return (
    <Link href={"/" + project.full_path} className={accent}>
      {[...parts.slice(0, -1), project.name].join(" / ")}
    </Link>
  );
}

function Row({
  icon: Icon,
  event,
  children,
  details,
}: {
  icon: LucideIcon;
  event: Event;
  children: ReactNode;
  details?: ReactNode;
}) {
  return (
    <li className="relative flex gap-3 pb-6 before:absolute before:top-7 before:bottom-0 before:left-3 before:w-px before:bg-line last:pb-0 last:before:hidden">
      <span className="grid size-6 shrink-0 place-items-center rounded-full bg-zinc-200/70 text-muted dark:bg-zinc-800">
        <Icon aria-hidden size={14} />
      </span>
      <div className="grid min-w-0 flex-1 gap-1 text-sm leading-6">
        <p className="min-w-0 wrap-anywhere">
          {children} at <ProjectName project={event.project} />
        </p>
        {details}
      </div>
      <span className="shrink-0 text-xs leading-6 text-muted">
        <TimeAgo value={event.created_at} />
      </span>
    </li>
  );
}

function PushRow({ event, change }: { event: Event; change: Ref }) {
  const { project } = event;
  const branch = change.kind === "branch";
  const removed = change.change === "removed";
  const name = (
    <code className="font-mono text-[13px] wrap-anywhere">{change.name}</code>
  );
  const verb = removed
    ? "Deleted " + change.kind
    : change.change === "created"
      ? "Pushed new " + change.kind
      : "Pushed to " + change.kind;
  return (
    <Row
      icon={removed ? Trash2 : branch ? GitCommitHorizontal : Tag}
      event={event}
      details={
        !removed &&
        branch &&
        change.after &&
        change.title && (
          <div className="grid min-w-0 text-[13px]">
            <p className="truncate">
              <Link
                href={link(project, "commit", change.after)}
                className={"font-mono " + accent}
              >
                {short(change.after)}
              </Link>{" "}
              · {change.title}
            </p>
            {change.before && change.more && (
              <p className="text-muted">
                … and more commits.{" "}
                <Link
                  href={link(
                    project,
                    "compare",
                    change.before + "..." + change.after,
                  )}
                  className={accent}
                >
                  Compare{" "}
                  <span className="font-mono">
                    {short(change.before)}...{short(change.after)}
                  </span>
                </Link>
              </p>
            )}
          </div>
        )
      }
    >
      <strong className="font-semibold">{verb}</strong>{" "}
      {removed ? (
        name
      ) : (
        <Link href={link(project, "tree", change.name)} className={accent}>
          {name}
        </Link>
      )}
    </Row>
  );
}

const ITEMS: Record<
  string,
  { verb: string; issue: LucideIcon; mr: LucideIcon }
> = {
  opened: { verb: "Opened", issue: CircleDot, mr: GitPullRequest },
  closed: { verb: "Closed", issue: CircleCheck, mr: GitPullRequestClosed },
  reopened: { verb: "Reopened", issue: RotateCcw, mr: RotateCcw },
  merged: { verb: "Accepted", issue: GitMerge, mr: GitMerge },
  approved: { verb: "Approved", issue: CheckCheck, mr: CheckCheck },
  commented: {
    verb: "Commented on",
    issue: MessageSquare,
    mr: MessageSquare,
  },
};

function ItemRow({ event }: { event: Event }) {
  const item = ITEMS[event.action];
  if (!(event.action in ITEMS) || event.iid == null) return null;
  const mr = event.target_type === "merge_request";
  const href =
    link(event.project, mr ? "merge_requests" : "issues", String(event.iid)) +
    (event.note_id == null ? "" : "#note_" + String(event.note_id));
  return (
    <Row icon={mr ? item.mr : item.issue} event={event}>
      <strong className="font-semibold">
        {item.verb} {mr ? "merge request" : "issue"}
      </strong>{" "}
      <Link href={href} className={accent}>
        {(mr ? "!" : "#") + String(event.iid)}
      </Link>
      {event.title && (
        <span className="text-muted"> &ldquo;{event.title}&rdquo;</span>
      )}
    </Row>
  );
}

/** What a person did, newest first, as in GitLab's activity feed. */
export function ActivityList({ events }: { events: Event[] }) {
  return (
    <ol aria-label="Activity" className="min-w-0">
      {events.flatMap((event) =>
        event.target_type === "push"
          ? event.refs.map((change) => (
              <PushRow
                key={String(event.id) + change.kind + change.name}
                event={event}
                change={change}
              />
            ))
          : [<ItemRow key={event.id} event={event} />],
      )}
    </ol>
  );
}
