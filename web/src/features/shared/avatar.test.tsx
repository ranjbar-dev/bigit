import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import {
  AvatarStack,
  ENTITY_TONES,
  EntityAvatar,
  TONES,
  UserAvatar,
  UserLink,
  avatarSource,
  avatarTone,
  entityInitials,
  entityTone,
  stillSource,
} from "./avatar";

afterEach(cleanup);

const ada = {
  id: 4,
  username: "ada",
  name: "Ada Lovelace",
  avatar_path: "/-/avatars/4?v=0123456789abcdef",
};

it("shows the same-origin image at a fixed size, lazily and decoratively", () => {
  const { container } = render(<UserAvatar user={ada} size={32} />);
  const img = container.querySelector("img");
  expect(img?.getAttribute("src")).toBe(ada.avatar_path);
  expect(img?.getAttribute("alt")).toBe("");
  expect(img?.getAttribute("loading")).toBe("lazy");
  expect(img?.getAttribute("width")).toBe("32");
  expect(img?.getAttribute("height")).toBe("32");
  // Reduced motion gets the first frame, without any script.
  expect(container.querySelector("source")?.getAttribute("media")).toBe(
    "(prefers-reduced-motion: reduce)",
  );
  expect(container.querySelector("source")?.getAttribute("srcset")).toBe(
    ada.avatar_path + "&still=1",
  );
  const root = container.firstElementChild as HTMLElement;
  expect(root.style.width).toBe("32px");
  expect(root.textContent).toBe("");
});

it("uses the still frame in dense rows", () => {
  const { container } = render(<UserAvatar user={ada} size={20} />);
  expect(container.querySelector("source")).toBeNull();
  expect(container.querySelector("img")?.getAttribute("src")).toBe(
    stillSource(ada.avatar_path),
  );
  expect(stillSource("/-/avatars/4")).toBe("/-/avatars/4?still=1");
});

it("falls back to initials when the image fails or is foreign", () => {
  const { container } = render(<UserAvatar user={ada} size={32} />);
  fireEvent.error(container.querySelector("img") as HTMLImageElement);
  expect(container.querySelector("img")).toBeNull();
  const fallback = container.querySelector("[data-avatar=initials]");
  expect(fallback?.getAttribute("data-initials")).toBe("AL");
  // The letters are drawn by CSS: they never join the row's text.
  expect(fallback?.textContent).toBe("");
  cleanup();
  const foreign = render(
    <UserAvatar
      user={{ ...ada, avatar_path: "https://gravatar.example/x" }}
      size={32}
    />,
  );
  expect(foreign.container.querySelector("img")).toBeNull();
});

it("derives a stable colour from the id, else from the name", () => {
  expect(avatarTone({ id: 9, name: "x" })).toBe(9 % TONES.length);
  const git = { name: "Grace Hopper" };
  expect(avatarTone(git)).toBe(avatarTone({ name: "grace hopper" }));
  const tones = new Set(
    ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"].map((name) =>
      avatarTone({ name }),
    ),
  );
  expect(tones.size).toBeGreaterThan(1);
  const { container } = render(<UserAvatar user={git} size={24} />);
  const face = container.querySelector("[data-avatar=initials]");
  expect(face?.className).toContain(TONES[avatarTone(git)].split(" ")[0]);
  expect(face?.getAttribute("data-initials")).toBe("GH");
});

it("marks bots and deleted users", () => {
  const { container } = render(
    <UserAvatar
      user={{ id: 2, username: "bigit-bot", name: "BGit Bot", is_bot: true }}
      size={32}
      alone
    />,
  );
  expect(container.querySelector("[data-avatar=bot]")).not.toBeNull();
  expect(screen.getByText("BGit Bot (bot)").className).toBe("sr-only");
  cleanup();
  const ghost = render(<UserAvatar user={null} size={24} alone />);
  expect(ghost.container.querySelector("[data-avatar=ghost]")).not.toBeNull();
  expect(screen.getByText("Deleted user")).toBeTruthy();
});

it("is named only when it stands alone", () => {
  const { container, rerender } = render(<UserAvatar user={ada} size={24} />);
  expect(container.querySelector(".sr-only")).toBeNull();
  expect(
    container.querySelector("[aria-hidden=true]")?.querySelector("img"),
  ).not.toBeNull();
  rerender(<UserAvatar user={ada} size={24} alone="Triggered by Ada" />);
  expect(container.querySelector(".sr-only")?.textContent).toBe(
    "Triggered by Ada",
  );
});

it("links a user to their profile, unless the account is gone", () => {
  render(<UserLink user={{ ...ada, username: "Ada" }} username />);
  expect(screen.getByText("@Ada")).toBeTruthy();
  expect(
    screen.getByRole("link", { name: /Ada Lovelace/ }).getAttribute("href"),
  ).toBe("/ada");
  cleanup();
  render(<UserLink user={{ ...ada, username: "ghost", name: "Ghost User" }} />);
  expect(screen.queryByRole("link")).toBeNull();
  expect(screen.getByText("Ghost User")).toBeTruthy();
});

it("stacks avatars, names each and collapses the rest", () => {
  const users = ["Ada", "Bob", "Cy", "Di", "Ed"].map((name, i) => ({
    id: i + 1,
    username: name.toLowerCase(),
    name,
  }));
  render(<AvatarStack users={users} max={3} label="Assignees" />);
  const list = screen.getByRole("list", { name: "Assignees" });
  expect(list.querySelectorAll("li")).toHaveLength(4);
  expect(screen.getByText("Ada").className).toBe("sr-only");
  expect(screen.getByText("and 2 more: Di, Ed")).toBeTruthy();
  cleanup();
  // One extra avatar is shown rather than "+1".
  render(<AvatarStack users={users.slice(0, 4)} max={3} />);
  expect(screen.getAllByRole("listitem")).toHaveLength(4);
  expect(screen.queryByText(/more/)).toBeNull();
});

it("counts members beyond the preview in the +N bubble", () => {
  const users = ["Ada", "Bob", "Cy", "Di", "Ed"].map((name, i) => ({
    id: i + 1,
    username: name.toLowerCase(),
    name,
  }));
  render(
    <AvatarStack users={users} total={12} max={4} label="Members of Code" />,
  );
  const list = screen.getByRole("list", { name: "Members of Code" });
  expect(list.querySelectorAll("li")).toHaveLength(5);
  expect(screen.getByText("+8")).toBeTruthy();
  expect(screen.getByText("and 8 more: Ed")).toBeTruthy();
  cleanup();
  // A full preview shows every avatar and no bubble.
  render(<AvatarStack users={users.slice(0, 2)} total={2} max={4} />);
  expect(screen.getAllByRole("listitem")).toHaveLength(2);
});

it("accepts only same-origin user, project and group avatar paths", () => {
  for (const path of [
    "/-/avatars/4?v=0123456789abcdef",
    "/-/avatars/project/12?v=0123456789abcdef",
    "/-/avatars/group/3?v=0123456789abcdef",
  ])
    expect(avatarSource(path, 0)).toBe(path);
  expect(avatarSource("/-/avatars/project/12", 2)).toBe(
    "/-/avatars/project/12?v=2",
  );
  for (const path of [
    "https://evil.example/-/avatars/project/1",
    "//evil.example/-/avatars/1",
    "/-/avatars/team/1",
    "/-/avatars/project/1/../../x",
    "/-/avatars/project/1?v=zz",
  ])
    expect(avatarSource(path, 0)).toBeUndefined();
});

it("draws a project or group default tile from its name and id", () => {
  expect(entityInitials("gateway")).toBe("G");
  expect(entityInitials("forex-terminal")).toBe("FT");
  expect(entityInitials("Web App v2")).toBe("WA");
  expect(entityInitials("  ")).toBe("?");
  expect(entityTone("project", 1)).not.toBe(entityTone("group", 1));
  const { container } = render(
    <EntityAvatar
      entity={{ id: 1, name: "forex-terminal" }}
      kind="project"
      size={48}
    />,
  );
  const root = container.firstElementChild as HTMLElement;
  expect(root.getAttribute("aria-hidden")).toBe("true");
  expect(root.style.width).toBe("48px");
  // Drawn by CSS: the letters never join the heading's text.
  expect(root.textContent).toBe("");
  const tile = container.querySelector("[data-avatar=initials]");
  expect(tile?.getAttribute("data-initials")).toBe("FT");
  expect(tile?.className).toContain(ENTITY_TONES[entityTone("project", 1)]);
  expect(container.querySelector("img")).toBeNull();
  cleanup();
  // Small tiles keep one letter.
  const small = render(
    <EntityAvatar
      entity={{ id: 1, name: "forex-terminal" }}
      kind="project"
      size={20}
    />,
  );
  expect(
    small.container
      .querySelector("[data-avatar=initials]")
      ?.getAttribute("data-initials"),
  ).toBe("F");
});

it("shows an uploaded project avatar and falls back when it fails", () => {
  const entity = {
    id: 12,
    name: "Gateway",
    avatar_path: "/-/avatars/project/12?v=0123456789abcdef",
  };
  const { container } = render(
    <EntityAvatar entity={entity} kind="project" size={40} />,
  );
  const img = container.querySelector("img") as HTMLImageElement;
  expect(img.getAttribute("src")).toBe(entity.avatar_path);
  expect(img.getAttribute("width")).toBe("40");
  expect(container.querySelector("source")?.getAttribute("srcset")).toBe(
    entity.avatar_path + "&still=1",
  );
  fireEvent.error(img);
  expect(container.querySelector("img")).toBeNull();
  expect(
    container
      .querySelector("[data-avatar=initials]")
      ?.getAttribute("data-initials"),
  ).toBe("G");
});
