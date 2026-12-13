import { render, screen, fireEvent } from "@testing-library/react";
import { expect, it } from "vitest";
import { Shell } from "./shell";
import Login from "@/app/login/page";

it("collapses navigation and exposes no working credential fields before authentication is available", () => {
  render(
    <Shell>
      <Login />
    </Shell>,
  );
  const toggle = screen.getByRole("button", { name: "Toggle sidebar" });
  fireEvent.click(toggle);
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  expect(screen.getByLabelText("Password").matches(":disabled")).toBe(true);
  expect(screen.getByRole("heading").textContent).toBe("Sign in to BiGit");
});
