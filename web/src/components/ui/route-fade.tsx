"use client";
import { useLayoutEffect, useRef, type ReactNode } from "react";
import { usePathname } from "next/navigation";
import { fadeIn } from "@/lib/motion";

/**
 * The page content region: fades in when the path changes (a client-side
 * route change, including tabs that are their own routes). Opacity only,
 * so nothing moves; the shell around it stays put. The first render does
 * not animate, so server-rendered HTML hydrates unchanged, and nothing
 * animates under prefers-reduced-motion. Full page loads cross-fade
 * through the CSS view transition in globals.css instead.
 */
export function RouteFade({
  children,
  className,
}: {
  children: ReactNode;
  className?: string;
}) {
  const pathname = usePathname();
  const ref = useRef<HTMLDivElement>(null);
  const shown = useRef(pathname);
  useLayoutEffect(() => {
    if (shown.current === pathname) return;
    shown.current = pathname;
    fadeIn(ref.current);
  }, [pathname]);
  return (
    <div ref={ref} data-route-fade="" className={className}>
      {children}
    </div>
  );
}
