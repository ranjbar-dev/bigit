"use client";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { cn } from "@/lib/utils";

const OPEN_MS = 250;
const CLOSE_MS = 200;
const GAP = 8;
const EDGE = 12;
/** The least height at which a card below its trigger is still worth reading. */
const USEFUL = 200;

type Place = {
  left: number;
  width: number;
  top?: number;
  bottom?: number;
  room: number;
};

/**
 * A preview shown while the pointer rests on its trigger or the keyboard focus
 * is in it. It can be pointed at, closes with Escape, and never replaces the
 * trigger: whatever it shows must also be reachable by following the link.
 * Touch opens nothing (a tap follows the link).
 */
export function HoverCard({
  label,
  content,
  width = 320,
  height = 320,
  className,
  children,
}: {
  label: string;
  /** Rendered only while the card is open. */
  content: () => ReactNode;
  /** The card's width, and the most height it takes, in pixels. */
  width?: number;
  height?: number;
  className?: string;
  children: ReactNode;
}) {
  const root = useRef<HTMLDivElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const [open, setOpen] = useState(false);
  const [place, setPlace] = useState<Place>();
  const later = (next: boolean) => {
    clearTimeout(timer.current);
    timer.current = setTimeout(
      () => {
        setOpen(next);
      },
      next ? OPEN_MS : CLOSE_MS,
    );
  };
  useEffect(
    () => () => {
      clearTimeout(timer.current);
    },
    [],
  );
  useLayoutEffect(() => {
    if (!open || !root.current) return;
    const box = root.current.getBoundingClientRect();
    const fits = Math.min(width, window.innerWidth - 2 * EDGE);
    const left = Math.max(
      EDGE,
      Math.min(box.left, window.innerWidth - fits - EDGE),
    );
    const below = window.innerHeight - box.bottom - GAP - EDGE;
    const above = box.top - GAP - EDGE;
    // Below, smaller if need be; above only when next to nothing fits below.
    setPlace(
      below >= Math.min(height, USEFUL) || below >= above
        ? {
            left,
            width: fits,
            top: box.bottom + GAP,
            room: Math.min(height, below),
          }
        : {
            left,
            width: fits,
            bottom: window.innerHeight - box.top + GAP,
            room: Math.min(height, above),
          },
    );
  }, [open, width, height]);
  useEffect(() => {
    if (!open) return;
    const close = () => {
      clearTimeout(timer.current);
      setOpen(false);
    };
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") close();
    };
    // The card is placed once; when the page moves under it, it goes.
    const scroll = (event: Event) => {
      if (!(
        event.target instanceof Node && card.current?.contains(event.target)
      ))
        close();
    };
    document.addEventListener("keydown", key);
    window.addEventListener("scroll", scroll, true);
    window.addEventListener("resize", close);
    return () => {
      document.removeEventListener("keydown", key);
      window.removeEventListener("scroll", scroll, true);
      window.removeEventListener("resize", close);
    };
  }, [open]);
  return (
    <div
      ref={root}
      className={className}
      onPointerEnter={(event) => {
        if (event.pointerType !== "touch") later(true);
      }}
      onPointerLeave={() => {
        later(false);
      }}
      onFocus={(event) => {
        // Not when a click put the focus there: the link is being followed.
        if (event.target.matches(":focus-visible")) later(true);
      }}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget)) later(false);
      }}
    >
      {children}
      {open && place && (
        <div
          ref={card}
          role="group"
          aria-label={label}
          style={{
            left: place.left,
            width: place.width,
            top: place.top,
            bottom: place.bottom,
            maxHeight: place.room,
          }}
          className={cn(
            "fixed z-50 flex cursor-default flex-col overflow-hidden rounded-xl border border-line bg-panel text-left text-sm font-normal text-zinc-950 shadow-lg dark:text-zinc-50",
          )}
        >
          {content()}
        </div>
      )}
    </div>
  );
}
