import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { encodeAvatar } from "@/features/profile/avatar-image";
import type { AvatarEntity } from "@/features/shared/avatar";
import { ApiFailure } from "@/lib/api/client";
import { AvatarSetting } from "./avatar_setting";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));
vi.mock("@/features/profile/avatar-image", async (original) => ({
  ...(await original<typeof import("@/features/profile/avatar-image")>()),
  encodeAvatar: vi.fn(),
}));

const revoke = vi.fn();
beforeEach(() => {
  URL.createObjectURL = vi.fn(() => "blob:preview");
  URL.revokeObjectURL = revoke;
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.mocked(encodeAvatar).mockReset();
});

const project: AvatarEntity = {
  id: 3,
  name: "forex-terminal",
  avatar_path: null,
};

function mount(entity = project, kind: "project" | "group" = "project") {
  const onSave = vi.fn(() => Promise.resolve());
  const onRemove = vi.fn(() => Promise.resolve());
  const view = render(
    <AvatarSetting
      kind={kind}
      entity={entity}
      onSave={onSave}
      onRemove={onRemove}
    />,
  );
  return { onSave, onRemove, ...view };
}
function choose(file: File) {
  fireEvent.change(screen.getByLabelText(/avatar$/), {
    target: { files: [file] },
  });
}

it("shows the default tile and no remove button without an avatar", () => {
  const { container } = mount();
  expect(
    container
      .querySelector("[data-avatar=initials]")
      ?.getAttribute("data-initials"),
  ).toBe("FT");
  expect(screen.getByLabelText("Project avatar")).toBeDefined();
  expect(screen.queryByRole("button", { name: "Remove avatar" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Save avatar" })).toBeNull();
});

it("rejects unsupported files without processing them", () => {
  const { onSave } = mount();
  choose(new File(["x"], "notes.txt", { type: "text/plain" }));
  expect(screen.getByRole("alert").textContent).toContain(
    "Choose a PNG, JPEG, WebP or GIF image.",
  );
  expect(encodeAvatar).not.toHaveBeenCalled();
  expect(onSave).not.toHaveBeenCalled();
});

it("previews the processed image, cancels, and saves it as PNG", async () => {
  vi.mocked(encodeAvatar).mockResolvedValue({
    blob: new Blob(["png"], { type: "image/png" }),
    base64: "cG5n",
    size: 256,
  });
  const { onSave } = mount();
  const logo = new File(["jpeg"], "logo.jpg", { type: "image/jpeg" });
  choose(logo);
  const preview = await screen.findByAltText("New project avatar preview");
  expect(preview.getAttribute("src")).toBe("blob:preview");
  expect(screen.getByText(/Preview at 256 × 256 pixels/)).toBeDefined();
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByAltText("New project avatar preview")).toBeNull();
  expect(revoke).toHaveBeenCalledWith("blob:preview");

  choose(logo);
  await screen.findByAltText("New project avatar preview");
  fireEvent.click(screen.getByRole("button", { name: "Save avatar" }));
  await waitFor(() => {
    expect(toast.success).toHaveBeenCalledWith("Project avatar updated");
  });
  expect(onSave).toHaveBeenCalledWith({ avatar_png: "cG5n" });
  expect(screen.queryByAltText("New project avatar preview")).toBeNull();
});

it("removes the current avatar", async () => {
  const { onRemove, container } = mount(
    {
      id: 7,
      name: "Team",
      avatar_path: "/-/avatars/group/7?v=0123456789abcdef",
    },
    "group",
  );
  expect(container.querySelector("img")?.getAttribute("src")).toBe(
    "/-/avatars/group/7?v=0123456789abcdef",
  );
  fireEvent.click(screen.getByRole("button", { name: "Remove avatar" }));
  await waitFor(() => {
    expect(toast.success).toHaveBeenCalledWith("Group avatar removed");
  });
  expect(onRemove).toHaveBeenCalledOnce();
});

it("shows the server's refusal and keeps the preview", async () => {
  vi.mocked(encodeAvatar).mockResolvedValue({
    blob: new Blob(["png"], { type: "image/png" }),
    base64: "cG5n",
    size: 64,
  });
  const { onSave } = mount();
  onSave.mockRejectedValue(new ApiFailure(403, undefined));
  choose(new File(["png"], "logo.png", { type: "image/png" }));
  await screen.findByAltText("New project avatar preview");
  fireEvent.click(screen.getByRole("button", { name: "Save avatar" }));
  expect((await screen.findByRole("alert")).textContent).not.toBe("");
  expect(screen.getByAltText("New project avatar preview")).toBeDefined();
  expect(toast.success).not.toHaveBeenCalled();
});
