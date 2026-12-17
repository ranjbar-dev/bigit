"use client";
import { useState, useSyncExternalStore, type ReactNode } from "react";
import Link from "next/link";
import { Bot, Ghost } from "lucide-react";
import { cn } from "@/lib/utils";

/**
 * The one way to show a person (docs/FRONTEND.md, "Showing users"). Avatars
 * come only from this origin (`/-/avatars/:id`); without one, or when the
 * image fails, initials on a colour derived from the user render with no
 * network request at all.
 */
export type AvatarSize = 16 | 20 | 24 | 32 | 40 | 64 | 96;

/** Any user reference from the API (`UserRef`, `ProjectMember`, `CiUser`…). */
export interface AvatarUser {
  id?: number | null;
  username?: string | null;
  name: string;
  avatar_path?: string | null;
  is_bot?: boolean | null;
}

// The avatar URL stays the same after an upload, so a local revision is added
// to the URL whenever this browser changes the image.
let revision = 0;
const listeners = new Set<() => void>();
export function bumpAvatarRevision() {
  revision += 1;
  listeners.forEach((listener) => {
    listener();
  });
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
function useAvatarRevision() {
  return useSyncExternalStore(
    subscribe,
    () => revision,
    () => 0,
  );
}

export function initials(user: { name: string; username?: string | null }) {
  const words = user.name.trim().split(/\s+/).filter(Boolean);
  const first = Array.from(words.at(0) ?? "").at(0);
  const last = words.length > 1 ? Array.from(words.at(-1) ?? "").at(0) : "";
  const letters = first
    ? first + (last ?? "")
    : (Array.from(user.username ?? "").at(0) ?? "?");
  return letters.toUpperCase();
}

/**
 * Only same-origin avatar paths are rendered. The server appends a content
 * version (`?v=` and 16 hex digits) that already changes with every upload;
 * an unversioned path gets the local revision instead.
 */
export function avatarSource(path: string | null | undefined, rev: number) {
  if (!path) return undefined;
  if (/^\/-\/avatars\/\d+\?v=[0-9a-f]{16}$/.test(path)) return path;
  if (!/^\/-\/avatars\/\d+$/.test(path)) return undefined;
  return rev ? path + "?v=" + String(rev) : path;
}

/** The first frame of an animated avatar (the same PNG for a still one). */
export function stillSource(src: string) {
  return src + (src.includes("?") ? "&" : "?") + "still=1";
}

/**
 * Fallback colours: 900 text on 100 in light mode and 200 on a 20% tint in
 * dark mode, all above 7:1 (WCAG AAA for the initials).
 */
export const TONES = [
  "bg-indigo-100 text-indigo-900 dark:bg-indigo-400/20 dark:text-indigo-200",
  "bg-emerald-100 text-emerald-900 dark:bg-emerald-400/20 dark:text-emerald-200",
  "bg-amber-100 text-amber-900 dark:bg-amber-400/20 dark:text-amber-200",
  "bg-rose-100 text-rose-900 dark:bg-rose-400/20 dark:text-rose-200",
  "bg-sky-100 text-sky-900 dark:bg-sky-400/20 dark:text-sky-200",
  "bg-violet-100 text-violet-900 dark:bg-violet-400/20 dark:text-violet-200",
  "bg-teal-100 text-teal-900 dark:bg-teal-400/20 dark:text-teal-200",
  "bg-orange-100 text-orange-900 dark:bg-orange-400/20 dark:text-orange-200",
] as const;

/** Stable tone index: from the user id, else from the username or name. */
export function avatarTone(user: AvatarUser) {
  if (user.id != null && user.id > 0) return user.id % TONES.length;
  // FNV-1a over the UTF-16 code units: the same name always gets one colour.
  let hash = 0x811c9dc5;
  for (const ch of (user.username || user.name).toLowerCase()) {
    hash ^= ch.codePointAt(0) ?? 0;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash % TONES.length;
}

/** The name an avatar standing alone is read as. */
export function displayName(user: AvatarUser | null | undefined) {
  if (!user) return "Deleted user";
  return (
    (user.name || (user.username ? "@" + user.username : "Unknown user")) +
    (user.is_bot ? " (bot)" : "")
  );
}

export function UserAvatar({
  user,
  size = 24,
  alone,
  className,
}: {
  /** `null` is a deleted (ghost) user. */
  user: AvatarUser | null | undefined;
  size?: AvatarSize;
  /**
   * The avatar is not next to the visible name: `true` reads the user's name
   * through `sr-only` text, a string reads that text instead.
   */
  alone?: boolean | string;
  className?: string;
}) {
  const rev = useAvatarRevision();
  const src = user ? avatarSource(user.avatar_path, rev) : undefined;
  const [failed, setFailed] = useState<string>();
  const label =
    typeof alone === "string" ? alone : alone ? displayName(user) : undefined;
  const circle = "size-full rounded-full border border-line";
  let face: ReactNode;
  if (!user)
    face = (
      <span
        data-avatar="ghost"
        className={cn(
          circle,
          "grid place-items-center border-dashed bg-zinc-100 text-zinc-700 dark:bg-zinc-800 dark:text-zinc-300",
        )}
      >
        <Ghost size={Math.round(size * 0.6)} />
      </span>
    );
  else if (src && failed !== src) {
    // Dense rows (24 px and smaller) always show the first frame; elsewhere an
    // animated avatar plays unless the viewer prefers reduced motion.
    const still = stillSource(src);
    const img = (
      // eslint-disable-next-line @next/next/no-img-element -- same-origin, fixed size, no optimizer
      <img
        src={size <= 24 ? still : src}
        alt=""
        width={size}
        height={size}
        loading="lazy"
        decoding="async"
        data-avatar="image"
        className={cn(circle, "object-cover")}
        onError={() => {
          setFailed(src);
        }}
      />
    );
    face =
      size <= 24 ? (
        img
      ) : (
        <picture className="contents">
          <source media="(prefers-reduced-motion: reduce)" srcSet={still} />
          {img}
        </picture>
      );
  } else
    face = (
      <span
        data-avatar="initials"
        className={cn(
          circle,
          // Drawn by CSS so the letters never join the text of the row
          // around the avatar (copying, `textContent`, find in page).
          "grid place-items-center leading-none font-semibold before:content-[attr(data-initials)]",
          TONES[avatarTone(user)],
        )}
        data-initials={initials(user)}
        style={{ fontSize: Math.max(8, Math.round(size * 0.4)) }}
      />
    );
  return (
    <span
      className={cn("relative inline-grid shrink-0 align-middle", className)}
      style={{ width: size, height: size }}
      title={label}
    >
      <span aria-hidden="true" className="contents">
        {face}
        {user?.is_bot && size >= 20 && (
          <span
            data-avatar="bot"
            className="absolute -right-1 -bottom-1 grid place-items-center rounded-full border border-panel bg-violet-700 text-white"
            style={{
              width: Math.max(12, Math.round(size * 0.45)),
              height: Math.max(12, Math.round(size * 0.45)),
            }}
          >
            <Bot size={Math.max(8, Math.round(size * 0.3))} />
          </span>
        )}
      </span>
      {label && <span className="sr-only">{label}</span>}
    </span>
  );
}

/**
 * Avatar and name. Links to `href` when given (BiGit has no user profile
 * page yet, so most callers pass none). `username` adds `@username`.
 */
export function UserLink({
  user,
  size = 20,
  href,
  username = false,
  className,
}: {
  user: AvatarUser | null | undefined;
  size?: AvatarSize;
  href?: string;
  username?: boolean;
  className?: string;
}) {
  const name = user
    ? user.name || (user.username ? "@" + user.username : "Unknown user")
    : "Deleted user";
  const body = (
    <>
      <UserAvatar user={user} size={size} />
      <span
        className="truncate font-medium"
        title={user?.username ? "@" + user.username : undefined}
      >
        {name}
      </span>
      {username && user?.username && user.name && (
        <span className="truncate text-muted">@{user.username}</span>
      )}
    </>
  );
  const shared = cn(
    "inline-flex max-w-full min-w-0 items-center gap-1.5 align-middle",
    className,
  );
  return href ? (
    <Link href={href} className={cn(shared, "hover:underline")}>
      {body}
    </Link>
  ) : (
    <span className={shared}>{body}</span>
  );
}

/**
 * Overlapping avatars for assignees, reviewers and participants. Each one is
 * named for screen readers; the rest collapse into "+N".
 */
export function AvatarStack({
  users,
  max = 3,
  size = 24,
  label,
  total,
  className,
}: {
  users: readonly AvatarUser[];
  max?: number;
  size?: AvatarSize;
  /** Names the list, e.g. "Assignees". */
  label?: string;
  /** How many there are when `users` is only the first few (member previews). */
  total?: number;
  className?: string;
}) {
  if (!users.length) return null;
  const count = Math.max(total ?? users.length, users.length);
  // Showing "+1" in place of one avatar saves nothing.
  const shown = count > max + 1 ? users.slice(0, max) : users;
  const rest = users.slice(shown.length);
  const more = count - shown.length;
  return (
    <ul
      aria-label={label}
      className={cn("flex shrink-0 items-center -space-x-1.5", className)}
    >
      {shown.map((user, i) => (
        <li key={user.id ?? user.username ?? i} className="flex">
          <UserAvatar
            user={user}
            size={size}
            alone
            className="rounded-full ring-2 ring-panel"
          />
        </li>
      ))}
      {more > 0 && (
        <li
          className="grid place-items-center rounded-full border border-line bg-zinc-100 px-1 text-xs font-semibold text-zinc-800 ring-2 ring-panel dark:bg-zinc-800 dark:text-zinc-100"
          style={{ minWidth: size, height: size }}
          title={
            rest.map(displayName).join(", ") +
            (more > rest.length ? (rest.length ? " and others" : "others") : "")
          }
        >
          <span aria-hidden="true">+{more}</span>
          <span className="sr-only">
            and {more} more
            {rest.length ? ": " + rest.map(displayName).join(", ") : ""}
          </span>
        </li>
      )}
    </ul>
  );
}

/**
 * A Git author or committer: the matched account's avatar when the API found
 * one (`author_user`), else initials from the Git name. The visible text is
 * the name recorded in the commit, as in GitLab.
 */
export function GitAuthor({
  user,
  name,
  size = 20,
  className,
}: {
  user: AvatarUser | null | undefined;
  name: string;
  size?: AvatarSize;
  className?: string;
}) {
  return (
    <span
      className={cn(
        "inline-flex max-w-full min-w-0 items-center gap-1.5 align-middle",
        className,
      )}
      title={user?.username ? "@" + user.username : undefined}
    >
      <UserAvatar user={user ?? { name }} size={size} />
      <span className="truncate">{name}</span>
    </span>
  );
}

/** Avatar and `@username`, for compact "by @user" lines. */
export function UserHandle({
  user,
  size = 16,
}: {
  user: AvatarUser & { username: string };
  size?: AvatarSize;
}) {
  return (
    <span className="inline-flex max-w-full min-w-0 items-center gap-1 align-middle">
      <UserAvatar user={user} size={size} />
      <span className="truncate" title={user.name || undefined}>
        @{user.username}
      </span>
    </span>
  );
}
