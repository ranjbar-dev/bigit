"use client";
import {
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from "react";
import { fadeIn } from "@/lib/motion";
import { cn } from "@/lib/utils";

/** Fast responses never flash a spinner: it shows after this long. */
export const SPINNER_DELAY_MS = 180;

/**
 * True once `active` has stayed true for `ms` milliseconds; false again as
 * soon as it turns false. `ms <= 0` is true at once.
 */
export function useDelayed(active = true, ms = SPINNER_DELAY_MS) {
  const [elapsed, setElapsed] = useState(ms <= 0);
  useEffect(() => {
    if (!active || ms <= 0) return;
    const timer = window.setTimeout(() => {
      setElapsed(true);
    }, ms);
    return () => {
      window.clearTimeout(timer);
      setElapsed(false);
    };
  }, [active, ms]);
  return active && elapsed;
}

const sizes = { sm: "size-4", md: "size-6", lg: "size-8" } as const;
export type SpinnerSize = keyof typeof sizes;

/**
 * The spinner graphic alone (decorative: the surrounding control or status
 * region names it). A faint ring with a turning arc in `currentColor`; under
 * prefers-reduced-motion the arc stands still.
 */
export function Spinner({
  size = "md",
  delay = 0,
  className,
}: {
  size?: SpinnerSize;
  /** Milliseconds before it shows (it keeps its space meanwhile). */
  delay?: number;
  className?: string;
}) {
  const shown = useDelayed(true, delay);
  return (
    <svg
      aria-hidden="true"
      focusable="false"
      viewBox="0 0 24 24"
      fill="none"
      data-spinner=""
      className={cn(
        sizes[size],
        "shrink-0 transition-opacity duration-150 ease-out motion-safe:animate-spin",
        !shown && "opacity-0",
        className,
      )}
    >
      <circle
        cx="12"
        cy="12"
        r="9"
        stroke="currentColor"
        strokeOpacity="0.25"
        strokeWidth="3"
      />
      <path
        d="M12 3a9 9 0 0 1 9 9"
        stroke="currentColor"
        strokeWidth="3"
        strokeLinecap="round"
      />
    </svg>
  );
}

const regions = {
  /** A whole page's content: centred in a region about a screen tall. */
  page: "min-h-[60dvh] w-full justify-center",
  /** A panel, list or tab: centred in the panel's usual height. */
  panel: "min-h-56 w-full justify-center",
  /** A line of text or a small block: no reserved height. */
  inline: "min-h-6",
} as const;
export type LoadingVariant = keyof typeof regions;
const spinnerSize = { page: "lg", panel: "md", inline: "sm" } as const;

/**
 * Fades in whatever replaces a loading region in its parent, so content
 * that arrives after a spinner does not pop in. The cleanup runs in the
 * commit that removes the region, before the new siblings are inserted;
 * the next frame (still before paint) fades in the elements that are new.
 */
function useFadeInReplacement(ref: RefObject<HTMLElement | null>) {
  useLayoutEffect(() => {
    const parent = ref.current?.parentElement;
    if (!parent) return;
    return () => {
      const before = new Set(Array.from(parent.children));
      const next =
        typeof window.requestAnimationFrame === "function"
          ? window.requestAnimationFrame.bind(window)
          : (callback: () => void) => window.setTimeout(callback, 0);
      next(() => {
        if (!parent.isConnected) return;
        for (const child of Array.from(parent.children))
          if (!before.has(child) && !child.hasAttribute("data-loading"))
            fadeIn(child);
      });
    };
  }, [ref]);
}

/**
 * The one loading indicator (docs/FRONTEND.md, "Loading and
 * transitions"). A `status` region that reserves the space its content
 * usually takes and shows a spinner after a short delay; the "Loading"
 * text is there for assistive technology from the start and visible under
 * prefers-reduced-motion, where the spinner does not turn.
 */
export function Loading({
  variant = "panel",
  label = "Loading",
  delay = SPINNER_DELAY_MS,
  className,
}: {
  variant?: LoadingVariant;
  /** Starts with "Loading", e.g. "Loading issues". */
  label?: string;
  delay?: number;
  /** Extra classes, e.g. a `min-h-*` matching the content it stands for. */
  className?: string;
}) {
  const shown = useDelayed(true, delay);
  const ref = useRef<HTMLDivElement>(null);
  useFadeInReplacement(ref);
  return (
    <div
      ref={ref}
      role="status"
      data-loading={variant}
      className={cn(
        "flex items-center text-muted",
        regions[variant],
        className,
      )}
    >
      <span
        data-shown={shown ? "" : undefined}
        className={cn(
          "flex items-center gap-2 transition-opacity duration-150 ease-out",
          shown ? "opacity-100" : "opacity-0",
        )}
      >
        <Spinner size={spinnerSize[variant]} />
        <span className="motion-safe:sr-only">{label}</span>
      </span>
    </div>
  );
}
