import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { RouteFade } from "./route-fade";

const navigation = vi.hoisted(() => ({ pathname: "/a" }));
vi.mock("next/navigation", () => ({ usePathname: () => navigation.pathname }));

let animate: ReturnType<typeof vi.fn>;
beforeEach(() => {
  navigation.pathname = "/a";
  animate = vi.fn();
  Element.prototype.animate = animate as unknown as Element["animate"];
});
afterEach(() => {
  cleanup();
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

it("renders its children in the content region without animating at first", () => {
  reducedMotion(false);
  render(
    <RouteFade className="mx-auto">
      <h1>Issues</h1>
    </RouteFade>,
  );
  const heading = screen.getByRole("heading", { name: "Issues" });
  expect(heading.parentElement?.className).toBe("mx-auto");
  expect(animate).not.toHaveBeenCalled();
});

it("fades the region in, opacity only, when the path changes", () => {
  reducedMotion(false);
  const { rerender } = render(<RouteFade>first</RouteFade>);
  navigation.pathname = "/b";
  rerender(<RouteFade>second</RouteFade>);
  expect(animate).toHaveBeenCalledTimes(1);
  expect(animate.mock.calls[0]?.[0]).toEqual([{ opacity: 0 }, { opacity: 1 }]);
  expect(animate.mock.calls[0]?.[1]).toMatchObject({ easing: "ease-out" });
  expect(animate.mock.contexts[0]).toBe(screen.getByText("second"));
  // Same path again (a search parameter change): no new fade.
  rerender(<RouteFade>second</RouteFade>);
  expect(animate).toHaveBeenCalledTimes(1);
});

it("does not animate under reduced motion", () => {
  reducedMotion(true);
  const { rerender } = render(<RouteFade>first</RouteFade>);
  navigation.pathname = "/b";
  rerender(<RouteFade>second</RouteFade>);
  expect(screen.getByText("second")).toBeTruthy();
  expect(animate).not.toHaveBeenCalled();
});
