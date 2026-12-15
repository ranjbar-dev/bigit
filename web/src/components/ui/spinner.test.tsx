import { useState } from "react";
import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Button } from "./button";
import { Loading, Spinner, SPINNER_DELAY_MS, useDelayed } from "./spinner";

let animate: ReturnType<typeof vi.fn>;
beforeEach(() => {
  animate = vi.fn();
  Element.prototype.animate = animate as unknown as Element["animate"];
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

function reducedMotion(reduce: boolean) {
  vi.stubGlobal(
    "matchMedia",
    (query: string) =>
      ({
        matches: reduce && query.includes("reduce"),
        media: query,
      }) as MediaQueryList,
  );
}

it("is a status region announcing Loading from the start", () => {
  render(<Loading label="Loading issues" />);
  const status = screen.getByRole("status");
  expect(status.textContent).toBe("Loading issues");
  // The graphic is decorative; the text names the region.
  expect(status.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
});

it("shows the spinner only after a short delay", () => {
  vi.useFakeTimers();
  render(<Loading />);
  const visual = screen.getByRole("status").firstElementChild;
  expect(visual?.className).toContain("opacity-0");
  act(() => {
    vi.advanceTimersByTime(SPINNER_DELAY_MS - 1);
  });
  expect(visual?.className).toContain("opacity-0");
  act(() => {
    vi.advanceTimersByTime(1);
  });
  expect(visual?.className).toContain("opacity-100");
});

it("reserves the space of what it stands for", () => {
  render(
    <>
      <Loading variant="page" />
      <Loading variant="panel" className="min-h-96" />
      <Loading variant="inline" />
    </>,
  );
  const [page, panel, inline] = screen.getAllByRole("status");
  expect(page.className).toContain("min-h-[60dvh]");
  expect(panel.className).toContain("min-h-96");
  expect(inline.className).not.toContain("w-full");
});

it("stands still and shows its text under reduced motion", () => {
  render(<Spinner />);
  const svg = document.querySelector("svg");
  // Rotation only under motion-safe; the label is only visually hidden
  // under motion-safe, so it shows when motion is reduced.
  expect(svg?.getAttribute("class")).toContain("motion-safe:animate-spin");
  cleanup();
  render(<Loading />);
  expect(screen.getByText("Loading").className).toBe("motion-safe:sr-only");
});

function Swap() {
  const [ready, setReady] = useState(false);
  return (
    <div data-testid="parent">
      <h2>Title</h2>
      {ready ? (
        <p>Content</p>
      ) : (
        <>
          <Loading />
          <button
            type="button"
            onClick={() => {
              setReady(true);
            }}
          >
            done
          </button>
        </>
      )}
    </div>
  );
}

it("fades in only the content that replaces it", async () => {
  reducedMotion(false);
  render(<Swap />);
  fireEvent.click(screen.getByRole("button", { name: "done" }));
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(animate).toHaveBeenCalledTimes(1);
  expect(animate.mock.contexts[0]).toBe(screen.getByText("Content"));
  expect(animate.mock.calls[0]?.[0]).toEqual([{ opacity: 0 }, { opacity: 1 }]);
});

it("does not fade under reduced motion", async () => {
  reducedMotion(true);
  render(<Swap />);
  fireEvent.click(screen.getByRole("button", { name: "done" }));
  await new Promise((resolve) => setTimeout(resolve, 30));
  expect(screen.getByText("Content")).toBeTruthy();
  expect(animate).not.toHaveBeenCalled();
});

it("useDelayed turns true after the delay and false when inactive", () => {
  vi.useFakeTimers();
  const { result, rerender } = renderHook(
    ({ active }: { active: boolean }) => useDelayed(active, 200),
    { initialProps: { active: true } },
  );
  expect(result.current).toBe(false);
  act(() => {
    vi.advanceTimersByTime(200);
  });
  expect(result.current).toBe(true);
  rerender({ active: false });
  expect(result.current).toBe(false);
  rerender({ active: true });
  expect(result.current).toBe(false);
  act(() => {
    vi.advanceTimersByTime(200);
  });
  expect(result.current).toBe(true);
});

it("useDelayed with no delay is true at once", () => {
  const { result } = renderHook(() => useDelayed(true, 0));
  expect(result.current).toBe(true);
});

it("a pending button keeps its label, width and name, with a spinner", () => {
  const { rerender } = render(<Button>Save changes</Button>);
  const button = screen.getByRole("button", { name: "Save changes" });
  expect(button.querySelector("svg")).toBeNull();
  rerender(<Button pending>Save changes</Button>);
  const busy = screen.getByRole<HTMLButtonElement>("button", {
    name: "Save changes",
  });
  expect(busy.disabled).toBe(true);
  expect(busy.querySelector("[data-spinner]")).not.toBeNull();
  expect(busy.querySelector(".opacity-0")?.textContent).toBe("Save changes");
});
