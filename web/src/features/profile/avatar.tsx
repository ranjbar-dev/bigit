"use client";
import { useState, useSyncExternalStore } from "react";
import Image from "next/image";
import type { Models } from "@/lib/api/client";
import { cn } from "@/lib/utils";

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

export function initials(user: Pick<Models["User"], "name" | "username">) {
  const words = user.name.trim().split(/\s+/).filter(Boolean);
  const first = Array.from(words.at(0) ?? "").at(0);
  const last = words.length > 1 ? Array.from(words.at(-1) ?? "").at(0) : "";
  const letters = first
    ? first + (last ?? "")
    : (Array.from(user.username).at(0) ?? "?");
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

export function UserAvatar({
  user,
  size = 32,
  className,
}: {
  user: Pick<Models["User"], "name" | "username" | "avatar_path">;
  size?: number;
  className?: string;
}) {
  const rev = useAvatarRevision();
  const src = avatarSource(user.avatar_path, rev);
  const [failed, setFailed] = useState<string>();
  const shared = cn(
    "shrink-0 rounded-full border border-line object-cover",
    className,
  );
  if (src && failed !== src)
    return (
      <Image
        src={src}
        alt=""
        width={size}
        height={size}
        unoptimized
        className={shared}
        style={{ width: size, height: size }}
        onError={() => {
          setFailed(src);
        }}
      />
    );
  return (
    <span
      aria-hidden="true"
      className={cn(
        shared,
        "grid place-items-center bg-indigo-100 font-semibold text-indigo-900 dark:bg-indigo-400/20 dark:text-indigo-200",
      )}
      style={{ width: size, height: size, fontSize: Math.round(size * 0.4) }}
    >
      {initials(user)}
    </span>
  );
}
