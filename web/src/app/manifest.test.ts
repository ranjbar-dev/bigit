// @vitest-environment node
import { readFileSync } from "node:fs";
import { NextRequest } from "next/server";
import { expect, it, vi } from "vitest";
import { middleware } from "@/middleware";
import manifest from "./manifest";

const hints = new Headers();
vi.mock("next/headers", () => ({ headers: () => Promise.resolve(hints) }));

it("uses the dark canvas when the browser requests it", async () => {
  hints.set("Sec-CH-Prefers-Color-Scheme", "dark");
  try {
    expect(await manifest()).toMatchObject({
      theme_color: "#09090b",
      background_color: "#09090b",
    });
  } finally {
    hints.delete("Sec-CH-Prefers-Color-Scheme");
  }
});

it("describes the installed app and ships matching PNG sizes", async () => {
  const app = await manifest();
  expect(app).toMatchObject({
    name: "BiGit",
    start_url: "/",
    theme_color: "#fafafa",
    background_color: "#fafafa",
  });
  expect(app.icons?.map((icon) => [icon.sizes, icon.purpose])).toEqual([
    ["192x192", undefined],
    ["512x512", undefined],
    ["512x512", "maskable"],
  ]);
  for (const icon of app.icons ?? []) {
    const png = readFileSync("public" + icon.src);
    expect(png.toString("ascii", 1, 4)).toBe("PNG");
    expect(icon.sizes).toBe(
      [png.readUInt32BE(16), png.readUInt32BE(20)].join("x"),
    );
  }
});

it("allows anonymous asset requests without opening unrelated routes", async () => {
  const request = (path: string) =>
    middleware(new NextRequest("https://example.test" + path));
  for (const path of [
    "/manifest.webmanifest",
    "/icon.svg",
    "/apple-icon.png",
    "/opengraph-image.png",
    ...((await manifest()).icons ?? []).map((icon) => icon.src),
  ]) {
    expect(request(path).status).toBe(200);
  }
  expect(request("/icons/project").status).toBe(307);
});
