"use client";
import { useEffect, useRef, type ReactNode } from "react";
import Link from "next/link";
import { usePathname } from "next/navigation";
import { useAccount } from "@/features/auth/account";
import { cn } from "@/lib/utils";
import { profileLinks } from "./links";

/** "User settings" context navigation wrapping every /-/profile page. */
export function ProfileLayout({ children }: { children: ReactNode }) {
  const pathname = usePathname();
  const user = useAccount().data;
  const links = user ? profileLinks(user) : [];
  const list = useRef<HTMLUListElement>(null);
  const loaded = links.length > 0;
  // On narrow screens the links scroll sideways; keep the current page visible.
  useEffect(() => {
    const strip = list.current;
    const current = strip?.querySelector<HTMLElement>('[aria-current="page"]');
    if (!strip || !current || strip.scrollWidth <= strip.clientWidth) return;
    const item = current.parentElement ?? current;
    strip.scrollLeft =
      item.offsetLeft - (strip.clientWidth - item.offsetWidth) / 2;
  }, [pathname, loaded]);
  return (
    <div className="grid min-w-0 gap-6 lg:grid-cols-[13rem_minmax(0,1fr)] lg:gap-10">
      <nav
        aria-label="User settings"
        className="min-w-0 lg:sticky lg:top-6 lg:self-start"
      >
        <p className="mb-2 hidden px-3 text-xs font-semibold tracking-wide text-muted uppercase lg:block">
          User settings
        </p>
        <ul
          ref={list}
          className="relative -mx-1 flex gap-1 overflow-x-auto px-1 pb-2 [scrollbar-width:thin] lg:mx-0 lg:grid lg:overflow-visible lg:px-0 lg:pb-0"
        >
          {links.map(({ href, label, icon: Icon }) => {
            const current = pathname === href;
            return (
              <li key={href} className="shrink-0">
                <Link
                  href={href}
                  aria-current={current ? "page" : undefined}
                  className={cn(
                    "flex min-h-9 items-center gap-2.5 rounded-lg px-3 font-medium whitespace-nowrap",
                    current
                      ? "bg-indigo-50 text-accent dark:bg-indigo-400/10"
                      : "text-muted hover:bg-zinc-100 hover:text-zinc-950 dark:hover:bg-zinc-800 dark:hover:text-zinc-50",
                  )}
                >
                  <Icon aria-hidden="true" size={16} className="shrink-0" />
                  {label}
                </Link>
              </li>
            );
          })}
        </ul>
      </nav>
      <div className="min-w-0">{children}</div>
    </div>
  );
}
