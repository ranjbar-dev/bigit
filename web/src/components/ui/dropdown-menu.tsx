"use client";
import type { ComponentProps } from "react";
import * as Menu from "@radix-ui/react-dropdown-menu";
import { Check } from "lucide-react";
import { cn } from "@/lib/utils";

export const DropdownMenu = Menu.Root;
export const DropdownMenuTrigger = Menu.Trigger;
export const DropdownMenuGroup = Menu.Group;
export const DropdownMenuRadioGroup = Menu.RadioGroup;

export function DropdownMenuContent({
  className,
  sideOffset = 6,
  ...props
}: ComponentProps<typeof Menu.Content>) {
  // Not portalled: the open menu stays inside the landmark of its trigger
  // (header, main), so all content is in a landmark, and the DOM order matches
  // the reading order. Radix positions it with fixed positioning, so parents
  // that clip their overflow do not cut it off.
  return (
    <Menu.Content
      sideOffset={sideOffset}
      className={cn(
        "z-50 max-h-[var(--radix-dropdown-menu-content-available-height)] min-w-56 overflow-y-auto rounded-xl border border-line bg-panel p-1.5 text-zinc-950 shadow-lg dark:text-zinc-50",
        className,
      )}
      {...props}
    />
  );
}

export function DropdownMenuItem({
  className,
  ...props
}: ComponentProps<typeof Menu.Item>) {
  return (
    <Menu.Item
      className={cn(
        "flex min-h-9 cursor-pointer items-center gap-2.5 rounded-md px-2.5 text-sm outline-none select-none data-[disabled]:pointer-events-none data-[disabled]:opacity-50 data-[highlighted]:bg-zinc-100 data-[highlighted]:text-zinc-950 dark:data-[highlighted]:bg-zinc-800 dark:data-[highlighted]:text-zinc-50 [&_svg]:size-4 [&_svg]:shrink-0 [&_svg]:text-muted",
        className,
      )}
      {...props}
    />
  );
}

export function DropdownMenuLabel({
  className,
  ...props
}: ComponentProps<typeof Menu.Label>) {
  return (
    <Menu.Label className={cn("px-2.5 py-2 text-sm", className)} {...props} />
  );
}

export function DropdownMenuSeparator({
  className,
  ...props
}: ComponentProps<typeof Menu.Separator>) {
  return (
    <Menu.Separator
      className={cn("-mx-1.5 my-1.5 h-px bg-line", className)}
      {...props}
    />
  );
}

/** One of several choices, with an optional line of explanation. */
export function DropdownMenuRadioItem({
  className,
  children,
  hint,
  ...props
}: ComponentProps<typeof Menu.RadioItem> & { hint?: string }) {
  return (
    <Menu.RadioItem
      className={cn(
        "flex cursor-pointer items-start gap-2.5 rounded-md py-2 pr-3 pl-2.5 text-sm outline-none select-none data-[highlighted]:bg-zinc-100 dark:data-[highlighted]:bg-zinc-800",
        className,
      )}
      {...props}
    >
      <span className="flex h-5 w-4 shrink-0 items-center">
        <Menu.ItemIndicator>
          <Check size={16} className="text-accent" aria-hidden />
        </Menu.ItemIndicator>
      </span>
      <span className="grid min-w-0">
        <span className="leading-5 font-medium">{children}</span>
        {hint && <span className="text-xs text-muted">{hint}</span>}
      </span>
    </Menu.RadioItem>
  );
}
