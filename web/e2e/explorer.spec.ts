import { login } from "./support/databases.ts";
import { connected, expect, test } from "./support/fixtures.ts";

test.describe("the explorer", () => {
  test("shows thousands of tables, drawing only those in view", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "Wide", { database: "wide" }));
    await expect(app.node("t_0001")).toBeVisible();
    await expect(app.node("Tables")).toContainText("3000");
    expect(await app.tree.getByRole("treeitem").count()).toBeLessThan(80);

    await app.tree.focus();
    await page.keyboard.press("End");
    await expect(app.node("t_3000")).toBeVisible();
    await page.keyboard.press("Home");
    await page.getByRole("searchbox", { name: "Find an object" }).fill("t_2999");
    await expect(app.node("t_2999")).toBeVisible();
    await expect(app.node("t_0001")).toHaveCount(0);
    await app.node("t_2999").locator(".label").click();
    await expect(app.editor).toContainText('"public"."t_2999"');
  });

  test("is operated with the keyboard", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.schemaReady("customers");
    await app.tree.focus();
    const active = async () => {
      const id = await app.tree.getAttribute("aria-activedescendant");
      return page.locator(`[id="${id}"]`);
    };
    await page.keyboard.press("Home");
    await expect(await active()).toContainText("PG");
    await page.keyboard.press("ArrowLeft");
    await expect(app.node("shop")).toHaveCount(0);
    await page.keyboard.press("ArrowRight");
    await expect(app.node("shop")).toBeVisible();
    // To a table by its letter, and open it.
    await page.keyboard.press("c");
    await expect(await active()).toContainText("customers");
    await page.keyboard.press("ArrowRight");
    await expect(app.node("plan")).toBeVisible();
    await page.keyboard.press("ArrowLeft");
    await page.keyboard.press("Enter");
    await expect(app.editor).toContainText('"public"."customers"');

    // The menu of a row, and back again.
    await app.tree.focus();
    await page.keyboard.press("Home");
    await page.keyboard.press("Shift+F10");
    await expect(page.getByRole("menuitem", { name: "New query" })).toBeVisible();
    await expect(page.getByRole("menu")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(app.tree).toBeFocused();
  });

  test("shows the databases that were chosen", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await expect(app.node("hidden")).toBeVisible();
    await page.getByRole("button", { name: "Manage..." }).click();
    const dialog = page.getByRole("dialog", { name: "Database instances" });
    await dialog.getByRole("searchbox", { name: "Search databases" }).fill("hid");
    await dialog.getByRole("checkbox", { name: "hidden" }).uncheck();
    await dialog.getByRole("button", { name: "Save visibility" }).click();
    await expect(app.node("hidden")).toHaveCount(0);
    await page.reload();
    await app.connect("PG");
    await expect(app.node("shop")).toBeVisible();
    await expect(app.node("hidden")).toHaveCount(0);
  });
});
