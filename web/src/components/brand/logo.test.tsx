import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import Link from "next/link";
import { Logo } from "./logo";

afterEach(cleanup);

it("titles the standalone mark and sizes both axes", () => {
  render(<Logo size={16} />);
  const mark = screen.getByRole("img", { name: "BiGit" });
  expect(mark.getAttribute("width")).toBe("16");
  expect(mark.getAttribute("height")).toBe("16");
});

it("names the home link once from visible text", () => {
  render(
    <Link href="/">
      <Logo variant="lockup" />
    </Link>,
  );
  const home = screen.getByRole("link", { name: "BiGit" });
  expect(home.textContent).toBe("BiGit");
  expect(home.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
});

it("can inherit a single color beside an existing name", () => {
  const { container } = render(<Logo monochrome decorative />);
  expect(screen.queryByRole("img")).toBeNull();
  expect(container.querySelector("rect")).toBeNull();
  expect(container.querySelector("path")?.getAttribute("stroke")).toBe(
    "currentColor",
  );
});
