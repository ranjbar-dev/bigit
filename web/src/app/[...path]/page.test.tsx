import { expect, it, vi } from "vitest";
import { link } from "@/features/repository/model";
import Resource from "./page";

vi.mock("@/features/namespaces/resources", () => ({ Overview: () => null }));
vi.mock("next/navigation", () => ({
  notFound: () => {
    throw new Error("not found");
  },
}));

/** The route the page shows for a URL, with segments encoded as Next.js passes them. */
async function route(url: string) {
  const page = await Resource({
    params: Promise.resolve({ path: url.slice(1).split("/") }),
  });
  return (page.props as { route: string[] }).route;
}
const project = { full_path: "group/app" };

it("opens refs and paths with reserved characters", async () => {
  expect(
    await route(link(project, "tree", "feat/318-notifications-requests-ux")),
  ).toEqual(["tree", "feat/318-notifications-requests-ux"]);
  expect(
    await route(link(project, "blob", "feat/one", "docs/a b#50%.md")),
  ).toEqual(["blob", "feat/one", "docs", "a b#50%.md"]);
  expect(await route("/group/app/-/edit/feat%2Fone/a.txt")).toEqual([
    "edit",
    "feat/one",
    "a.txt",
  ]);
  expect(await route("/group/app/-/releases/v1%2Frc")).toEqual([
    "releases",
    "v1/rc",
  ]);
});

it.each([
  "/group/app/-/blob/main/%2E%2E/secret",
  "/group/app/-/blob/main/a%2Fb",
  "/group/app/-/blob/main/a%5Cb",
  "/group/app/-/edit/main/a%2F..%2Fb",
  "/group/app/-/tree/..%2Fmain",
  "/group/app/-/tree/main%00",
  "/group/app/-/tree/%E0%A4%A",
  "/group%2Fapp/-/tree/main",
])("refuses %s", async (url) => {
  await expect(route(url)).rejects.toThrow("not found");
});
