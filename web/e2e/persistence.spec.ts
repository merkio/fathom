// What survives a reload, and a server that restarts.
import type { Page } from "@playwright/test";
import { address, LIMITED_PASSWORD, login } from "./support/databases.ts";
import { App, connected, expect, test } from "./support/fixtures.ts";

/** Resolves when the page has written the tabs with this text to the server. */
function tabsSaved(page: Page, text: string): Promise<unknown> {
  return new Promise((resolve) => {
    page.on("websocket", (socket) => {
      socket.on("framesent", (frame) => {
        const sent = String(frame.payload);
        if (sent.includes('"SaveTabs"') && sent.includes(text)) resolve(undefined);
      });
    });
  });
}

test.describe("after a reload", () => {
  test("tabs and saved queries come back", async ({ page, server, api }) => {
    const saved = tabsSaved(page, "SELECT 2 AS two");
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.write("SELECT 1 AS one");
    await page.keyboard.press("ControlOrMeta+s");
    const dialog = page.getByRole("dialog", { name: "Save query" });
    await expect(dialog.getByLabel("Name")).toBeFocused();
    await dialog.getByLabel("Name").fill("First one");
    await page.keyboard.press("Enter");
    await expect(app.status).toContainText("Saved `First one`");

    await page.getByRole("button", { name: "New query tab" }).click();
    await app.switchTo("empty_db");
    await app.write("SELECT 2 AS two");
    await saved;

    await page.reload();
    await expect(page.getByRole("button", { name: "First one", exact: true })).toBeVisible();
    await app.connect("PG");
    await expect(page.getByRole("tab")).toHaveText([/First one/, /PG #2/]);
    await expect(app.editor).toContainText("SELECT 1 AS one");
    await page.getByRole("tab", { name: "PG #2" }).click();
    await expect(app.database).toHaveValue("empty_db");
    await expect(app.editor).toContainText("SELECT 2 AS two");

    // Unsaved changes are marked, and Ctrl+S saves in place.
    await page.getByRole("tab", { name: "First one" }).click();
    await app.editor.click();
    await page.keyboard.press("End");
    await page.keyboard.type(" ");
    await expect(page.getByRole("tab", { name: /unsaved First one/ })).toBeVisible();
    await page.keyboard.press("ControlOrMeta+s");
    await expect(page.getByRole("tab", { name: /unsaved/ })).toHaveCount(0);

    await page.getByRole("button", { name: "Delete saved query First one" }).click();
    await page.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(page.getByRole("button", { name: "First one", exact: true })).toHaveCount(0);
    await expect(page.getByRole("tab", { name: "First one" })).toBeVisible();
  });

  test("the history, the theme and the layout come back", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.run("SELECT 'remember me' AS x");
    await expect(app.cell("remember me")).toBeVisible();
    await page.getByRole("button", { name: "Layout" }).click();
    await page.getByRole("checkbox", { name: "History panel" }).check();
    await page.keyboard.press("Escape");
    const history = page.getByRole("complementary", { name: "History" });
    await expect(history.getByRole("button", { name: /remember me/ })).toBeVisible();
    await page.getByRole("button", { name: /Theme: follows the system/ }).click();
    await page.getByRole("button", { name: /Theme: light/ }).click();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");

    await page.reload();
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    await app.connect("PG");
    await app.write("");
    await history.getByRole("button", { name: /remember me/ }).click();
    await expect(app.editor).toContainText("SELECT 'remember me' AS x");
  });
});

test.describe("a server that restarts", () => {
  // Declared: passwords typed in the browser do not survive the restart.
  test.use({
    config: async ({}, use) => {
      const at = address("postgres");
      await use(
        `[[connection]]\nname = "Kept"\ndriver = "postgres"\nhost = "${at.host}"\nport = ${at.port}\n` +
          `database = "shop"\nuser = "limited"\npassword = { env = "E2E_DECLARED_PASSWORD" }\n`,
      );
    },
    serverEnv: { E2E_DECLARED_PASSWORD: LIMITED_PASSWORD },
  });

  test("is waited for, and what was open comes back without running anything", async ({
    page,
    server,
  }) => {
    const executed: string[] = [];
    let after = false;
    page.on("websocket", (socket) => {
      socket.on("framesent", (frame) => {
        if (after && String(frame.payload).includes('"Execute"')) executed.push(String(frame.payload));
      });
    });
    const app = new App(page);
    await app.goto(server);
    await app.connect("Kept");
    await app.run("SELECT name FROM customers ORDER BY id");
    await expect(app.cell("Olivia")).toBeVisible();
    await page.getByRole("button", { name: "New query tab" }).click();
    await app.switchTo("empty_db");
    await app.run("SELECT pg_sleep(600)");
    await expect(app.results).toContainText("Running...");

    await server.kill();
    after = true;
    const banner = page.getByRole("alert").filter({ hasText: "Reconnecting" });
    await expect(banner).toBeVisible();
    await expect(app.results).toContainText("it was not run again");

    await server.launch();
    await expect(banner).toHaveCount(0);
    await expect(app.status).toContainText("Connected");
    await expect(page.getByRole("tab")).toHaveCount(2);
    await expect(app.database).toHaveValue("empty_db");
    await expect(page.locator(".toolbar")).not.toContainText("not open");
    await page.getByRole("tab", { name: "Kept #1" }).click();
    await expect(app.cell("Olivia")).toBeVisible();
    expect(executed).toEqual([]);
    await app.run("SELECT 'again' AS x");
    await expect(app.cell("again")).toBeVisible();
  });
});

test.describe("a typed password", () => {
  test("must be typed again after a restart, and the tabs wait for it", async ({ page, server, api }) => {
    const admin = login("postgres", "PG");
    const app = await connected(page, server, api, admin);
    await app.write("SELECT 5 AS five");
    await server.kill();
    await server.launch();
    await expect(page.getByRole("alert").filter({ hasText: "Reconnecting" })).toHaveCount(0);
    await expect(app.status).toContainText(/password/i);
    await expect(app.editor).toContainText("SELECT 5 AS five");
    await expect(page.locator(".toolbar")).toContainText("not connected");

    await app.instance("PG").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Edit..." }).click();
    await page.getByRole("dialog").getByLabel("Password").fill(admin.password);
    await page.getByRole("dialog").getByRole("button", { name: "Save" }).click();
    await page.locator(".toolbar").getByRole("button", { name: "Connect" }).click();
    await expect(app.status).toContainText("Connected to `PG`");
    await expect(page.getByRole("tab")).toHaveCount(1);
    await app.editor.click();
    await page.keyboard.press("ControlOrMeta+Enter");
    await expect(app.cell("5")).toBeVisible();
  });
});
