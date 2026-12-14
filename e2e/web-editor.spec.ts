import { expect as baseExpect, test, type Page } from "@playwright/test";
import { call, setup, shots, type Schema } from "./m7";

// The whole suite runs these beside other specs on one stack: allow for load.
const expect = baseExpect.configure({ timeout: 15000 });

test.describe.configure({ mode: "serial", timeout: 90000 });

let page: Page;
let base: string;
let api: string;
const errors: string[] = [];

test.beforeAll(async ({ browser, baseURL }) => {
  test.setTimeout(120000);
  ({ page, base, api } = await setup(browser, baseURL, "Editor"));
  page.on("pageerror", (error) => errors.push(error.message));
});

test.afterAll(async () => {
  await page?.context().close();
});

const commit = () => page.getByRole("form", { name: "Commit changes" });
async function type(name: string, text: string) {
  const editor = page.getByRole("textbox", { name });
  await editor.click();
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Delete");
  await editor.pressSequentially(text);
}
const file = (ref: string, path: string) =>
  call<Schema["RepositoryFile"]>(
    page,
    "GET",
    api + "/repository/files/" + encodeURIComponent(path) + "?ref=" + ref,
  );
const text = (data: Schema["RepositoryFile"]) =>
  Buffer.from(data.content ?? "", "base64").toString("utf8");

test("a new file is committed from the directory menu", async () => {
  await page.setViewportSize({ width: 1280, height: 900 });
  await page.goto(base + "/-/tree/main");
  await page.getByRole("button", { name: "Add to this directory" }).click();
  await page.getByRole("menuitem", { name: "New file" }).click();
  await page.waitForURL(base + "/-/new/main");
  await expect(commit().getByRole("button", { name: "Commit changes" })).toBeEnabled();
  await page.getByLabel("File name").fill("docs/guide.md");
  await type("Content of docs/guide.md", "# Guide");
  await commit().getByLabel("Commit message").fill("Add the guide");
  await shots(page, "editor-new");
  await commit().getByRole("button", { name: "Commit changes" }).click();
  await page.waitForURL(base + "/-/blob/main/docs/guide.md");
  expect(text(await file("main", "docs/guide.md"))).toBe("# Guide");
});

test("an edit goes to a new branch and opens a merge request", async () => {
  await page.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(base + "/-/edit/main/docs/guide.md");
  await expect(page.getByRole("textbox", { name: "Edit docs/guide.md" })).toContainText(
    "# Guide",
  );
  await type("Edit docs/guide.md", "# Guide\n\nMore text.");
  await commit().getByLabel("Commit to a new branch").check();
  await commit().getByLabel("New branch name").fill("guide-update");
  await expect(
    commit().getByLabel("Create a merge request for this change"),
  ).toBeChecked();
  await shots(page, "editor-edit");
  await commit().getByRole("button", { name: "Commit changes" }).click();
  await page.waitForURL(/\/-\/merge_requests\/new\?/);
  expect(new URL(page.url()).searchParams.get("merge_request[source_branch]")).toBe(
    "guide-update",
  );
  expect(text(await file("guide-update", "docs/guide.md"))).toContain("More text.");
  expect(text(await file("main", "docs/guide.md"))).toBe("# Guide");
});

test("a stale edit is refused as a conflict", async () => {
  await page.goto(base + "/-/edit/main/docs/guide.md");
  await expect(commit().getByRole("button", { name: "Commit changes" })).toBeVisible();
  await call(page, "PUT", api + "/repository/files/docs%2Fguide.md", {
    branch: "main",
    commit_message: "Change elsewhere",
    content: "# Changed elsewhere",
  } satisfies Schema["UpdateFile"]);
  await type("Edit docs/guide.md", "# My version");
  await commit().getByRole("button", { name: "Commit changes" }).click();
  await expect(commit().getByRole("alert")).toContainText(
    "Someone changed this file or the branch since you opened it.",
  );
  expect(text(await file("main", "docs/guide.md"))).toBe("# Changed elsewhere");
  await shots(page, "editor-conflict");
});

test("files are uploaded, directories created and files deleted", async () => {
  await page.goto(base + "/-/upload/main/docs");
  await expect(commit().getByRole("button", { name: "Upload file" })).toBeEnabled();
  await page.getByLabel("File").setInputFiles({
    name: "logo.txt",
    mimeType: "text/plain",
    buffer: Buffer.from("uploaded bytes"),
  });
  await commit().getByRole("button", { name: "Upload file" }).click();
  await page.waitForURL(base + "/-/blob/main/docs/logo.txt");
  expect(text(await file("main", "docs/logo.txt"))).toBe("uploaded bytes");

  await page.goto(base + "/-/create_dir/main");
  await expect(commit().getByRole("button", { name: "Create directory" })).toBeEnabled();
  await page.getByLabel("Directory name").fill("assets");
  await commit().getByRole("button", { name: "Create directory" }).click();
  await page.waitForURL(base + "/-/tree/main/assets");
  await expect(page.getByText(".gitkeep")).toBeVisible();

  await page.goto(base + "/-/blob/main/docs/logo.txt");
  await page.getByRole("button", { name: "Delete", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Delete logo.txt" });
  await expect(dialog.getByRole("button", { name: "Delete file" })).toBeEnabled();
  await shots(page, "editor-delete", true);
  await dialog.getByRole("button", { name: "Delete file" }).click();
  await page.waitForURL(base + "/-/tree/main/docs");
  await call(
    page,
    "GET",
    api + "/repository/files/docs%2Flogo.txt?ref=main",
    undefined,
    404,
  );
});

test("the pipeline editor commits the configuration", async () => {
  await page.goto(base + "/-/ci/editor");
  await page.getByRole("button", { name: "Configure pipeline" }).click();
  await expect(commit().getByRole("button", { name: "Commit changes" })).toBeEnabled();
  await commit().getByLabel("Commit message").fill("Add CI");
  await commit().getByRole("button", { name: "Commit changes" }).click();
  await expect(page.getByText("· unsaved changes")).toHaveCount(0);
  await expect(commit().getByRole("button", { name: "Commit changes" })).toBeDisabled();
  expect(text(await file("main", ".bigit-ci.yml")).length).toBeGreaterThan(10);
  expect(errors).toEqual([]);
});

test("description templates fill new issues and ask before replacing text", async () => {
  await call(page, "POST", api + "/repository/files/.bigit%2Fissue_templates%2FBug.md", {
    branch: "main",
    commit_message: "Add an issue template",
    content: "## Steps to reproduce",
  } satisfies Schema["CreateFile"]);
  await page.goto(base + "/-/issues/new");
  const picker = page.getByLabel("Description template");
  await picker.selectOption("Bug");
  await expect(page.getByLabel("Description", { exact: true })).toHaveValue(
    "## Steps to reproduce",
  );
  await page.getByLabel("Description", { exact: true }).fill("My own text");
  await picker.selectOption("");
  await picker.selectOption("Bug");
  await expect(
    page.getByText("Replace the description with the Bug template?", {
      exact: false,
    }),
  ).toBeVisible();
  await shots(page, "template-ask", true);
  await page.getByRole("button", { name: "Keep my text" }).click();
  await expect(page.getByLabel("Description", { exact: true })).toHaveValue(
    "My own text",
  );
  expect(errors).toEqual([]);
});
