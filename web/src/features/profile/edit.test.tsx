import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api, type Models } from "@/lib/api/client";
import { EditProfile } from "./edit";
import {
  MAX_GIF_BYTES,
  MAX_SOURCE_BYTES,
  checkAvatarFile,
  checkGif,
  encodeAvatar,
  inspectGif,
  squareCrop,
  toBase64,
} from "./avatar-image";
import { makeUser } from "./testing";

vi.mock("./avatar-image", async (original) => ({
  ...(await original<typeof import("./avatar-image")>()),
  encodeAvatar: vi.fn(),
}));

const revoke = vi.fn();
beforeEach(() => {
  URL.createObjectURL = vi.fn(() => "blob:preview");
  URL.revokeObjectURL = revoke;
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.mocked(encodeAvatar).mockReset();
});

function renderPage(user: Models["User"]) {
  const client = new QueryClient({
    defaultOptions: { queries: { staleTime: Infinity, retry: false } },
  });
  client.setQueryData(["user"], user);
  render(
    <QueryClientProvider client={client}>
      <EditProfile />
    </QueryClientProvider>,
  );
  return client;
}
function patchReturns(user: Models["User"]) {
  return vi.spyOn(api, "PATCH").mockResolvedValue({
    response: new Response(),
    data: user,
  });
}
function choose(file: File) {
  fireEvent.change(screen.getByLabelText(/avatar$/), {
    target: { files: [file] },
  });
}

it("validates avatar files before decoding them", () => {
  expect(checkAvatarFile({ type: "image/svg+xml", size: 10 })).toMatch(/PNG/);
  expect(checkAvatarFile({ type: "image/png", size: 0 })).toMatch(/empty/);
  expect(
    checkAvatarFile({ type: "image/jpeg", size: MAX_SOURCE_BYTES + 1 }),
  ).toMatch(/10 MB/);
  expect(checkAvatarFile({ type: "image/webp", size: 2048 })).toBeUndefined();
});

it("center-crops to a square no larger than the limit", () => {
  expect(squareCrop(1200, 800, 512)).toEqual({
    sx: 200,
    sy: 0,
    side: 800,
    target: 512,
  });
  expect(squareCrop(100, 300, 512)).toEqual({
    sx: 0,
    sy: 100,
    side: 100,
    target: 100,
  });
});

it("encodes PNG bytes as base64", async () => {
  const bytes = new Uint8Array([137, 80, 78, 71, 255, 0]);
  expect(await toBase64(new Blob([bytes]))).toBe("iVBOR/8A");
});

it("shows read-only username and email and rejects an empty name", async () => {
  const patch = patchReturns(makeUser());
  renderPage(makeUser());
  expect(screen.getByLabelText<HTMLInputElement>("Username").value).toBe("ada");
  expect(screen.getByLabelText<HTMLInputElement>("Username").readOnly).toBe(
    true,
  );
  expect(screen.getByLabelText<HTMLInputElement>("Email").value).toBe(
    "ada@example.org",
  );
  const name = screen.getByLabelText("Full name");
  fireEvent.change(name, { target: { value: "   " } });
  if (name instanceof HTMLInputElement && name.form)
    fireEvent.submit(name.form);
  expect((await screen.findByRole("alert")).textContent).toMatch(/full name/);
  expect(patch).not.toHaveBeenCalled();
});

it("saves a trimmed display name", async () => {
  const patch = patchReturns(makeUser({ name: "Ada King" }));
  const client = renderPage(makeUser());
  fireEvent.change(screen.getByLabelText("Full name"), {
    target: { value: "  Ada King " },
  });
  fireEvent.click(
    screen.getByRole("button", { name: "Update profile settings" }),
  );
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/user", {
      body: { name: "Ada King" },
    });
  });
  await waitFor(() => {
    expect(client.getQueryData<Models["User"]>(["user"])?.name).toBe(
      "Ada King",
    );
  });
});

it("rejects unsupported avatar files without processing them", async () => {
  const patch = patchReturns(makeUser());
  renderPage(makeUser());
  choose(new File(["<svg/>"], "logo.svg", { type: "image/svg+xml" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(
    /PNG, JPEG, WebP or GIF/,
  );
  expect(encodeAvatar).not.toHaveBeenCalled();
  expect(patch).not.toHaveBeenCalled();
});

it("previews a processed avatar, allows cancelling, and uploads it as PNG", async () => {
  vi.mocked(encodeAvatar).mockResolvedValue({
    blob: new Blob(["png"], { type: "image/png" }),
    base64: "cG5n",
    size: 512,
  });
  const patch = patchReturns(makeUser({ avatar_path: "/-/avatars/4" }));
  renderPage(makeUser());
  const photo = new File(["jpeg"], "me.jpg", { type: "image/jpeg" });
  choose(photo);
  const preview = await screen.findByAltText("New avatar preview");
  expect(preview.getAttribute("src")).toBe("blob:preview");
  expect(screen.getByText(/Preview at 512 × 512 pixels/)).toBeDefined();
  expect(encodeAvatar).toHaveBeenCalledWith(photo);
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByAltText("New avatar preview")).toBeNull();
  expect(revoke).toHaveBeenCalledWith("blob:preview");

  choose(photo);
  await screen.findByAltText("New avatar preview");
  fireEvent.click(screen.getByRole("button", { name: "Save avatar" }));
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/user", {
      body: { avatar_png: "cG5n" },
    });
  });
  expect(
    await screen.findByRole("button", { name: "Remove avatar" }),
  ).toBeDefined();
  expect(screen.getByLabelText("Replace avatar")).toBeDefined();
});

it("reports images that cannot be processed", async () => {
  const { AvatarError } = await import("./avatar-image");
  vi.mocked(encodeAvatar).mockRejectedValue(
    new AvatarError("This image is too detailed to fit in 512 KB."),
  );
  renderPage(makeUser());
  choose(new File(["x"], "noise.png", { type: "image/png" }));
  expect((await screen.findByRole("alert")).textContent).toMatch(/512 KB/);
  expect(screen.queryByRole("button", { name: "Save avatar" })).toBeNull();
});

it("removes the current avatar", async () => {
  const patch = patchReturns(makeUser({ avatar_path: null }));
  renderPage(makeUser({ avatar_path: "/-/avatars/4" }));
  fireEvent.click(screen.getByRole("button", { name: "Remove avatar" }));
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/user", {
      body: { remove_avatar: true },
    });
  });
  await waitFor(() => {
    expect(screen.queryByRole("button", { name: "Remove avatar" })).toBeNull();
  });
  expect(screen.getByLabelText("Upload avatar")).toBeDefined();
});

/** A GIF's block structure (pixel data is not decoded by `inspectGif`). */
function gif(
  width: number,
  height: number,
  delays: number[],
  extra: number[] = [],
) {
  const bytes = [
    ...Array.from("GIF89a", (c) => c.charCodeAt(0)),
    width & 255,
    width >> 8,
    height & 255,
    height >> 8,
    0x80,
    0,
    0,
    ...[0, 0, 0, 255, 255, 255],
    // A comment extension is skipped.
    0x21,
    0xfe,
    3,
    104,
    105,
    33,
    0,
  ];
  for (const delay of delays)
    bytes.push(
      ...[0x21, 0xf9, 4, 0, delay & 255, delay >> 8, 0, 0],
      ...[
        0x2c,
        0,
        0,
        0,
        0,
        width & 255,
        width >> 8,
        height & 255,
        height >> 8,
        0,
      ],
      ...[2, 2, 0x4c, 0x01, 0],
    );
  return new Uint8Array([...bytes, 0x3b, ...extra]);
}

it("reads a GIF's frames and checks the animated avatar limits", () => {
  const info = inspectGif(gif(64, 48, [1, 10, 10]));
  // Delays under 20 ms count as 20 ms, as the server stores them.
  expect(info).toEqual({
    width: 64,
    height: 48,
    frames: 3,
    pixels: 3 * 64 * 48,
    durationMs: 20 + 100 + 100,
  });
  expect(inspectGif(gif(8, 8, [10, 10], [0]))).toBeUndefined();
  expect(inspectGif(gif(8, 8, [10]).slice(0, 30))).toBeUndefined();
  expect(inspectGif(new Uint8Array([0x89, 0x50, 0x4e, 0x47]))).toBeUndefined();
  const ok = { width: 64, height: 64, frames: 2, pixels: 2, durationMs: 40 };
  expect(checkGif(100, ok)).toBeUndefined();
  expect(checkGif(MAX_GIF_BYTES + 1, ok)).toMatch(/2 MB/);
  expect(checkGif(100, { ...ok, width: 513 })).toMatch(/512 × 512/);
  expect(checkGif(100, { ...ok, frames: 121 })).toMatch(/120 frames/);
  expect(checkGif(100, { ...ok, pixels: 64 * 512 * 512 + 1 })).toMatch(
    /too many pixels/,
  );
  expect(checkGif(100, { ...ok, durationMs: 60_001 })).toMatch(/60 seconds/);
});

it("keeps an animated GIF animated and uploads it as GIF", async () => {
  const patch = patchReturns(makeUser({ avatar_path: "/-/avatars/4" }));
  renderPage(makeUser());
  const bytes = gif(32, 32, [10, 10]);
  choose(new File([bytes], "wave.gif", { type: "image/gif" }));
  expect(
    await screen.findByText(/Animated preview at 32 × 32 pixels/),
  ).toBeDefined();
  // Not flattened in the browser: the original GIF is sent for the server to re-encode.
  expect(encodeAvatar).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "Save avatar" }));
  await waitFor(() => {
    expect(patch).toHaveBeenCalledWith("/api/v1/user", {
      body: { avatar_gif: btoa(String.fromCharCode(...bytes)) },
    });
  });
});

it("explains which animated GIF limit a file breaks", async () => {
  const patch = patchReturns(makeUser());
  renderPage(makeUser());
  choose(
    new File([gif(8, 8, Array<number>(121).fill(2))], "long.gif", {
      type: "image/gif",
    }),
  );
  expect((await screen.findByRole("alert")).textContent).toMatch(/120 frames/);
  expect(patch).not.toHaveBeenCalled();
});

it("flattens a single-frame GIF to PNG in the browser", async () => {
  vi.mocked(encodeAvatar).mockResolvedValue({
    blob: new Blob(["png"], { type: "image/png" }),
    base64: "cG5n",
    size: 8,
  });
  renderPage(makeUser());
  const still = new File([gif(8, 8, [0])], "dot.gif", { type: "image/gif" });
  choose(still);
  expect(await screen.findByText(/^Preview at 8 × 8 pixels/)).toBeDefined();
  expect(encodeAvatar).toHaveBeenCalledWith(still);
});
