import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RenderedMarkdown } from "./rendered";

const HTML =
  '<h2><a href="#user-content-setup" aria-hidden="true" class="anchor"></a>Setup</h2>' +
  '<ul class="contains-task-list"><li class="task-list-item">' +
  '<input class="task-list-item-checkbox" data-task-index="0" disabled="" type="checkbox"> measure</li></ul>';

describe("RenderedMarkdown", () => {
  afterEach(cleanup);

  it("names the task boxes and keeps hidden anchors out of the tab order", () => {
    const { container } = render(
      <RenderedMarkdown html={HTML} onToggleTask={() => Promise.resolve()} />,
    );
    const box = screen.getByRole("checkbox", { name: "measure" });
    expect((box as HTMLInputElement).disabled).toBe(false);
    expect(container.querySelector("a.anchor")?.getAttribute("tabindex")).toBe(
      "-1",
    );
  });

  it("keeps the names when the parent renders again", () => {
    const toggle = () => Promise.resolve();
    const { rerender } = render(
      <RenderedMarkdown html={HTML} onToggleTask={toggle} />,
    );
    const box = screen.getByRole("checkbox", { name: "measure" });
    rerender(
      <RenderedMarkdown html={HTML} className="p-4" onToggleTask={toggle} />,
    );
    // The same node, still named: React did not replace the inner HTML.
    expect(screen.getByRole("checkbox", { name: "measure" })).toBe(box);
  });

  it("scrolls to the heading the address names", () => {
    const scroll = vi.fn();
    Element.prototype.scrollIntoView = scroll;
    window.history.replaceState(null, "", "#setup");
    const html = '<h2><a id="user-content-setup"></a>Setup</h2>';
    const { container } = render(<RenderedMarkdown html={html} />);
    expect(scroll.mock.contexts).toEqual([container.querySelector("a")]);
    window.history.replaceState(null, "", "#other");
    window.dispatchEvent(new HashChangeEvent("hashchange"));
    expect(scroll).toHaveBeenCalledTimes(1);
    window.history.replaceState(null, "", window.location.pathname);
  });
});
