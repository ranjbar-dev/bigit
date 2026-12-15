/** Fade length for route changes and content replacing a spinner. */
export const FADE_MS = 150;

/** True when the user asked the system for less motion. */
export function prefersReducedMotion() {
  return (
    typeof window !== "undefined" &&
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

/**
 * Fades an element in (opacity only, so nothing moves). Uses the Web
 * Animations API: no stylesheet or inline style is left behind, and the
 * element is back to its own opacity when the animation ends. Does nothing
 * under prefers-reduced-motion or where the API is missing.
 */
export function fadeIn(element: Element | null | undefined) {
  if (!element || prefersReducedMotion()) return undefined;
  if (typeof element.animate !== "function") return undefined;
  return element.animate([{ opacity: 0 }, { opacity: 1 }], {
    duration: FADE_MS,
    easing: "ease-out",
  });
}
