import { login } from "./support/databases.ts";
import { App, connected, expect, test } from "./support/fixtures.ts";

test.describe("databases per tab", () => {
  test("switches each tab on its own, and sets the default", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await expect(app.database).toHaveValue("shop");
    await app.run("SELECT current_database()");
    await expect(app.cell("shop")).toBeVisible();

    await page.getByRole("button", { name: "New query tab" }).click();
    await app.switchTo("empty_db");
    await app.run("SELECT current_database()");
    await expect(app.cell("empty_db")).toBeVisible();

    await page.getByRole("tab", { name: "PG #1" }).click();
    await expect(app.database).toHaveValue("shop");
    await expect(app.cell("shop")).toBeVisible();

    await page.getByRole("tab", { name: "PG #2" }).click();
    await page.getByRole("button", { name: "Set as default" }).click();
    await expect(app.status).toContainText("`PG` now starts in `empty_db`");

    await expect(page.getByRole("button", { name: "Set as default" })).toHaveCount(0);
    api.send("LoadConnections");
    const stored = await api.event<{ Ok: { database: string }[] }>("Connections");
    expect(stored.Ok[0]!.database).toBe("empty_db");

    await app.instance("PG").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Disconnect" }).click();
    await expect(page.getByRole("tab")).toHaveCount(0);
    await app.connect("PG");
    // The tabs come back, each in its own database.
    await expect(page.getByRole("tab")).toHaveCount(2);
    await page.getByRole("tab", { name: "PG #2" }).click();
    await expect(app.database).toHaveValue("empty_db");
    await page.getByRole("tab", { name: "PG #1" }).click();
    await expect(app.database).toHaveValue("shop");
  });

  test("asks before a switch drops staged edits", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.run("SELECT * FROM customers ORDER BY id");
    await app.cell("Olivia").dblclick();
    await page.getByRole("textbox", { name: "New value of name" }).fill("Olive");
    await page.keyboard.press("Enter");
    await app.database.selectOption("empty_db");
    const ask = page.getByRole("dialog", { name: "Switch database?" });
    await ask.getByRole("button", { name: "Cancel" }).click();
    await expect(app.database).toHaveValue("shop");
    await expect(app.results).toContainText("1 pending change");
    await app.database.selectOption("empty_db");
    await ask.getByRole("button", { name: "Discard and switch" }).click();
    await expect(app.database).toHaveValue("empty_db");
    await expect(app.results).toContainText("Run a query to see results");
  });

  test("follows USE on MySQL, and queries the database the tab shows", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("mysql", "My"));
    await expect(app.database).toHaveValue("shop");
    await app.run("USE empty_db");
    await expect(app.database).toHaveValue("empty_db");
    await app.run("SELECT DATABASE() AS db");
    await expect(app.cell("empty_db")).toBeVisible();
    await app.switchTo("shop");
    await app.run("SELECT name FROM customers ORDER BY id");
    await expect(app.cell("Olivia")).toBeVisible();
  });

  test("opens a table from the explorer without running it", async ({ page, server, api }) => {
    await api.save(login("postgres", "PG"));
    const app = new App(page);
    await app.goto(server);
    await app.connect("PG");
    await app.node("customers").locator(".label").click();
    await expect(app.editor).toContainText('SELECT * FROM "public"."customers" LIMIT 100;');
    await expect(app.results).toContainText("Run a query to see results");
    await app.node("customers").locator(".twisty").click();
    await expect(app.node("plan")).toContainText("text");
    await expect(app.node("Views")).toBeVisible();
  });

  test("starts a new query in a database and closes it again", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.node("empty_db").click({ button: "right" });
    await expect(page.getByRole("menuitem", { name: "Close" })).toBeDisabled();
    await page.getByRole("menuitem", { name: "New query here" }).click();
    await expect(app.database).toHaveValue("empty_db");
    await expect(page.locator(".toolbar")).not.toContainText(/Opening|not open/);
    await app.node("empty_db").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Close" }).click();
    await expect(page.locator(".toolbar")).toContainText("not open");
    await app.run("SELECT 7 AS seven");
    await expect(app.status).toContainText("run again when it is open");
    await expect(page.locator(".toolbar")).not.toContainText("not open");
  });
});
