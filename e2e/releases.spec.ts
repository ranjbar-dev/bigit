import { expect as baseExpect, test, type Page } from "@playwright/test";
import { call, setup, shots, type Schema } from "./m7";
import { expectRef } from "./ref-selector";

// The whole suite runs these beside other specs on one stack: allow for load.
const expect = baseExpect.configure({ timeout: 15000 });

test.describe.configure({ mode: "serial", timeout: 90000 });

let page: Page;
let base: string;
let api: string;
const errors: string[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  ({ page, base, api } = await setup(browser, baseURL, "Releases"));
  page.on("pageerror", (error) => errors.push(error.message));
  await call(page, "POST", api + "/milestones", {
    title: "1.0",
  } satisfies Schema["CreateMilestone"]);
});

test.afterAll(async () => {
  await page?.context().close();
});

const form = () => page.getByRole("form", { name: /^(New|Edit) release$/ });

test("a release is created with a new tag and an asset link", async () => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/-/releases");
  await expect(
    page.getByRole("heading", { name: "Getting started with releases" }),
  ).toBeVisible();
  await shots(page, "releases-empty");
  await page.getByRole("link", { name: "Create a new release" }).click();
  await page.waitForURL(base + "/-/releases/new");
  await expect(form().getByRole("button", { name: "Create release" })).toBeEnabled();
  await form().getByLabel("Tag name").fill("v1.0.0");
  await expect(
    form().getByText("This tag doesn’t exist yet: it is created with the release."),
  ).toBeVisible();
  await expectRef(form(), "Create from", "main");
  await form().getByLabel("Release title").fill("First release");
  await form().getByLabel("1.0").check();
  await form().getByLabel("Release notes").fill("The **first** one.");
  await form().getByRole("button", { name: "Add link" }).click();
  const link = form().getByRole("group", { name: "Asset link 1" });
  await link.getByLabel("URL").fill("ftp://example.com/bin");
  await link.getByLabel("Link title").fill("Linux binary");
  await link.getByLabel("Type").selectOption("package");
  await form().getByRole("button", { name: "Create release" }).click();
  await expect(form().getByRole("alert")).toHaveText(
    "Only http and https URLs are allowed.",
  );
  await link.getByLabel("URL").fill("https://example.com/bin/linux");
  await shots(page, "release-form");
  await form().getByRole("button", { name: "Create release" }).click();
  await page.waitForURL(base + "/-/releases/v1.0.0");
  const release = page.getByRole("article", { name: "First release" });
  await expect(release.getByText("Latest release")).toBeVisible();
  await expect(release.locator("strong", { hasText: "first" })).toBeVisible();
  await expect(release.getByRole("link", { name: /Linux binary/ })).toHaveAttribute(
    "href",
    "https://example.com/bin/linux",
  );
  await expect(release.getByRole("link", { name: "Source code (zip)" })).toBeVisible();
  await expect(release.getByRole("link", { name: "Milestone 1.0" })).toBeVisible();
  await shots(page, "release-view");
});

test("the release is edited and the tags page links to it", async () => {
  await page.getByRole("link", { name: "Edit release First release" }).click();
  await page.waitForURL(base + "/-/releases/v1.0.0/edit");
  await expect(form().getByRole("button", { name: "Save changes" })).toBeEnabled();
  await expect(form().getByLabel("Tag name")).toHaveAttribute("readonly", "");
  await form().getByLabel("Release title").fill("First stable release");
  await form().getByRole("button", { name: "Remove asset link 1" }).click();
  await form().getByRole("button", { name: "Add link" }).click();
  const link = form().getByRole("group", { name: "Asset link 1" });
  await link.getByLabel("URL").fill("https://example.com/runbook");
  await link.getByLabel("Link title").fill("Runbook");
  await link.getByLabel("Type").selectOption("runbook");
  await form().getByRole("button", { name: "Save changes" }).click();
  await page.waitForURL(base + "/-/releases/v1.0.0");
  const release = page.getByRole("article", { name: "First stable release" });
  await expect(release.getByRole("link", { name: /Runbook/ })).toBeVisible();
  await expect(release.getByRole("link", { name: /Linux binary/ })).toHaveCount(0);

  await page.goto(base + "/-/tags");
  await page.getByRole("link", { name: "Release v1.0.0" }).click();
  await page.waitForURL(base + "/-/releases/v1.0.0");

  await page.goto(base + "/-/releases/permalink/latest");
  await page.waitForURL(base + "/-/releases/v1.0.0");
});

test("an upcoming release is listed and a release is deleted", async () => {
  await call(page, "POST", api + "/repository/tags", {
    name: "v2.0.0",
    ref_name: "main",
  } satisfies Schema["CreateRef"]);
  await page.goto(base + "/-/tags");
  await page.getByRole("link", { name: "Create release for v2.0.0" }).click();
  await page.waitForURL(/\/-\/releases\/new\?tag_name=v2\.0\.0$/);
  await expect(form().getByLabel("Tag name")).toHaveValue("v2.0.0");
  await expect(form().getByText("An existing tag.")).toBeVisible();
  await form().getByLabel("Release date").fill("2099-01-01T10:00");
  await expect(form().getByRole("button", { name: "Create release" })).toBeEnabled();
  await form().getByRole("button", { name: "Create release" }).click();
  await page.waitForURL(base + "/-/releases/v2.0.0");
  await page.goto(base + "/-/releases");
  await expect(
    page.getByRole("article", { name: "v2.0.0" }).getByText("Upcoming release"),
  ).toBeVisible();
  await expect(
    page.getByRole("article", { name: "First stable release" }).getByText(
      "Latest release",
    ),
  ).toBeVisible();
  await shots(page, "releases-list");
  await page.getByRole("link", { name: "Edit release v2.0.0" }).click();
  await page.getByRole("button", { name: "Delete release" }).click();
  await page
    .getByRole("dialog", { name: "Delete release?" })
    .getByRole("button", { name: "Delete release" })
    .click();
  await page.waitForURL(base + "/-/releases");
  await expect(page.getByRole("article", { name: "v2.0.0" })).toHaveCount(0);
  expect(errors).toEqual([]);
});
