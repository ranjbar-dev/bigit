"use client";
import Link from "next/link";
import { CircleHelp, Keyboard, LogOut, UserRound, Wrench } from "lucide-react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import type { Models } from "@/lib/api/client";
import { UserAvatar } from "./avatar";
import { profileHref } from "@/features/people/model";
import { profileLinks } from "./links";

export function UserMenu({
  user,
  onSignOut,
  onShortcuts,
}: {
  user: Models["User"];
  onSignOut: () => void;
  /** Opens the keyboard shortcuts dialog (from the shortcuts provider). */
  onShortcuts?: () => void;
}) {
  const links = profileLinks(user);
  return (
    <DropdownMenu modal={false}>
      <DropdownMenuTrigger
        aria-label={"User menu for @" + user.username}
        className="grid size-10 shrink-0 cursor-pointer place-items-center rounded-full hover:bg-zinc-100 data-[state=open]:bg-zinc-100 dark:hover:bg-zinc-800 dark:data-[state=open]:bg-zinc-800"
      >
        <UserAvatar user={user} size={32} />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="w-64">
        <DropdownMenuLabel className="flex items-center gap-3">
          <UserAvatar user={user} size={40} />
          <span className="grid min-w-0">
            <strong className="truncate font-semibold">{user.name}</strong>
            <span className="truncate text-xs text-muted">
              @{user.username}
            </span>
          </span>
        </DropdownMenuLabel>
        <DropdownMenuSeparator />
        <DropdownMenuGroup>
          {!user.enrollment_required && (
            <DropdownMenuItem asChild>
              <Link href={profileHref(user.username)}>
                <UserRound aria-hidden="true" />
                Your profile
              </Link>
            </DropdownMenuItem>
          )}
          {links.map(({ href, menu, icon: Icon }) => (
            <DropdownMenuItem key={href} asChild>
              <Link href={href}>
                <Icon aria-hidden="true" />
                {menu}
              </Link>
            </DropdownMenuItem>
          ))}
        </DropdownMenuGroup>
        {user.is_admin && !user.enrollment_required && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuItem asChild>
              <Link href="/-/admin/users">
                <Wrench aria-hidden="true" />
                Admin area
              </Link>
            </DropdownMenuItem>
          </>
        )}
        {!user.enrollment_required && (
          <>
            <DropdownMenuSeparator />
            <DropdownMenuItem asChild>
              <Link href="/-/help">
                <CircleHelp aria-hidden="true" />
                Help
              </Link>
            </DropdownMenuItem>
            {onShortcuts && (
              <DropdownMenuItem onSelect={onShortcuts}>
                <Keyboard aria-hidden="true" />
                Keyboard shortcuts
              </DropdownMenuItem>
            )}
          </>
        )}
        <DropdownMenuSeparator />
        <DropdownMenuItem onSelect={onSignOut}>
          <LogOut aria-hidden="true" />
          Sign out
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
