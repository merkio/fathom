import { unique, type Api } from "./support/api.ts";
import { login } from "./support/databases.ts";
import { connected, expect, test } from "./support/fixtures.ts";

/** A table of this test's own, with three rows. */
async function table(api: Api): Promise<string> {
  const admin = login("postgres", "seed", { database: "scratch" });
  const id = await api.save(admin);
  const name = unique("people");
  await api.execute(
    id,
    `CREATE TABLE ${name} (id int PRIMARY KEY, name text, plan text)`,
    `INSERT INTO ${name} VALUES (1, 'Olivia', 'Free'), (2, 'Liam', NULL), (3, E'two\\nlines', 'Pro')`,
  );
  return name;
}

test.describe("row editing", () => {
  test("stages, reviews and applies edits and deletions", async ({ page, server, api }) => {
    const name = await table(api);
    const app = await connected(page, server, api, login("postgres", "PG", { database: "scratch" }));
    await app.run(`SELECT * FROM ${name} ORDER BY id`);

    await app.cell("Free").dblclick();
    const field = page.getByRole("textbox", { name: "New value of plan" });
    await field.fill("Team");
    await field.press("Enter");
    await expect(app.results).toContainText("1 pending change");
    // Leaving a cell with line breaks as it was stages nothing.
    await app.cell("two↵lines").dblclick();
    await page.getByRole("textbox", { name: "New value of name" }).press("Enter");
    await expect(app.results).toContainText("1 pending change");

    await app.grid.getByRole("checkbox", { name: "Select row 2" }).check();
    await app.results.getByRole("button", { name: "Delete" }).click();
    await expect(app.results).toContainText("1 edit · 1 deletion · not applied to database");

    await page.keyboard.press("ControlOrMeta+Shift+Enter");
    const review = page.getByRole("dialog", { name: "Review changes" });
    await expect(review).toContainText(`2 changes to public.${name}`);
    await expect(review).toContainText("1 row will be permanently deleted.");
    await expect(review.getByRole("row", { name: /Update 1 plan/ })).toContainText("Team");
    await expect(review.getByRole("row", { name: /Delete 2/ })).toContainText("Liam");
    await review.getByRole("button", { name: "Apply 2 changes" }).click();

    await expect(review).toHaveCount(0);
    await expect(app.status).toContainText("Applied 2 change(s) in one transaction");
    await expect(app.cell("Team")).toBeVisible();
    await expect(app.cell("Liam")).toHaveCount(0);
  });

  test("says that edits inside your transaction are not committed", async ({ page, server, api }) => {
    const name = await table(api);
    const app = await connected(page, server, api, login("postgres", "PG", { database: "scratch" }));
    await app.run("BEGIN");
    await expect(app.results).toContainText("affected");
    await app.run(`SELECT * FROM ${name} ORDER BY id`);
    await app.cell("Free").dblclick();
    await page.getByRole("textbox", { name: "New value of plan" }).fill("Trial");
    await page.keyboard.press("Enter");
    await app.results.getByRole("button", { name: "Review & apply" }).click();
    await page.getByRole("button", { name: "Apply 1 change" }).click();
    await expect(app.status).toContainText("open transaction");
    await expect(app.status).toContainText("NOT committed");
    await app.run("ROLLBACK");
    await expect(app.results).toContainText("affected");
    await app.run(`SELECT * FROM ${name} ORDER BY id`);
    await expect(app.cell("Free")).toBeVisible();
  });

  test("refuses writes and editing on a read-only connection", async ({ page, server, api }) => {
    const name = await table(api);
    const app = await connected(page, server, api, login("postgres", "Ro", { readOnly: true, database: "scratch" }));
    await expect(app.node("Ro (read-only)")).toBeVisible();
    await app.run(`DELETE FROM ${name}`);
    await expect(app.results.getByRole("alert")).toContainText(/read-only/i);
    await app.run(`SELECT * FROM ${name} ORDER BY id`);
    await app.cell("Olivia").dblclick();
    // The value is shown instead of edited.
    await expect(page.getByRole("dialog")).toContainText("Olivia");
    await page.keyboard.press("Escape");
    await app.grid.getByRole("checkbox", { name: "Select row 1" }).check();
    await expect(app.results.getByRole("button", { name: "Delete" })).toBeDisabled();
  });
});
