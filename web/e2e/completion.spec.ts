// Completion, signature help, snippets and underlines: all in the browser, never on the network.
import type { Page } from "@playwright/test";
import { login } from "./support/databases.ts";
import { connected, expect, test, type App } from "./support/fixtures.ts";

async function ready(page: Page, app: App) {
  await app.schemaReady("customers");
  await app.editor.click();
}

/** Everything sent from now on: HTTP requests and WebSocket frames. */
function traffic(page: Page): { sent: string[]; watch: () => void } {
  const sent: string[] = [];
  let watching = false;
  page.on("websocket", (socket) => {
    socket.on("framesent", (frame) => {
      // Keeping the tab's text is the only thing typing may send.
      if (watching && !String(frame.payload).startsWith('{"Command":{"SaveTabs"')) {
        sent.push(String(frame.payload));
      }
    });
  });
  page.on("request", (request) => {
    if (watching) sent.push(request.url());
  });
  return { sent, watch: () => (watching = true) };
}

test.describe("completion", () => {
  test("is fuzzy, knows aliases, CTEs and joins, and uses no network", async ({ page, server, api }) => {
    const net = traffic(page);
    const app = await connected(page, server, api, login("postgres", "PG"));
    await ready(page, app);
    // Whatever connecting still loads has arrived once the status settled.
    await expect(app.status).toContainText("Connected to `PG`");
    net.watch();

    // Fuzzy: the starts of words.
    await page.keyboard.type("SELECT * FROM oi");
    await expect(app.popup.getByRole("option").first()).toContainText("order_items");
    // Tab accepts.
    await page.keyboard.press("Tab");
    await expect(app.editor).toContainText("SELECT * FROM order_items oi");

    // Columns behind an alias.
    await app.write("SELECT c. FROM customers c");
    await page.keyboard.press("Home");
    for (let i = 0; i < "SELECT c.".length; i++) await page.keyboard.press("ArrowRight");
    await page.keyboard.type("pl");
    await expect(app.popup.getByRole("option").first()).toContainText("plan");
    // Enter is a new line, unless asked: the highlight was moved.
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("ArrowUp");
    await page.keyboard.press("Enter");
    await expect(app.editor).toContainText("SELECT c.plan FROM customers c");

    // A common table expression and its columns.
    await app.write("WITH recent AS (SELECT total AS amount FROM orders) SELECT  FROM recent");
    for (let i = 0; i < " FROM recent".length; i++) await page.keyboard.press("ArrowLeft");
    await page.keyboard.type("am");
    await expect(app.popup.getByRole("option").first()).toContainText("amount");
    await page.keyboard.press("Escape");
    await expect(app.popup).toHaveCount(0);
    await app.write("");
    await page.keyboard.type("WITH recent AS (SELECT 1) SELECT * FROM rec");
    await expect(app.popup.getByRole("option").first()).toContainText("recent");

    // A join from the foreign key, with its condition.
    await app.write("");
    await page.keyboard.type("SELECT * FROM orders o JOIN ");
    await page.keyboard.press("Control+Space");
    await expect(app.popup.getByRole("option").first()).toContainText("customers c ON o.customer_id = c.id");
    await page.keyboard.press("Enter");
    await expect(app.editor).toContainText("SELECT * FROM orders o JOIN customers c ON o.customer_id = c.id");

    // Signature help, and an underline under a name that does not exist.
    await app.write("");
    await page.keyboard.type("SELECT coalesce(");
    await expect(page.locator(".signature")).toContainText(/coalesce\(/i);
    await app.write("SELECT emial FROM customers");
    await expect(page.locator(".sql-unknown")).toHaveText("emial");

    // A snippet, filled in with Tab.
    await app.write("");
    await page.keyboard.type("sel");
    await expect(app.popup.getByRole("option").filter({ hasText: "snip" }).first()).toBeVisible();
    await page.keyboard.press("Escape");
    await app.write("");
    await page.keyboard.type("selw");
    await page.keyboard.press("Tab");
    await page.keyboard.type("customers");
    await page.keyboard.press("Escape");
    await expect(app.editor).toContainText("from customers");

    // `*` becomes the columns, on request.
    await app.write("SELECT * FROM customers");
    await page.keyboard.press("Home");
    for (let i = 0; i < "SELECT *".length; i++) await page.keyboard.press("ArrowRight");
    await page.keyboard.press("Control+Space");
    await app.popup.getByRole("option").first().click();
    await expect(app.editor).toContainText("SELECT id, name, plan, note FROM customers");

    expect(net.sent).toEqual([]);
  });

  test("lets Escape then Tab leave the editor", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await ready(page, app);
    await page.keyboard.type("sel");
    await expect(app.popup).toBeVisible();
    // Esc closes the popup, and Tab then types a tab, as on the desktop.
    await page.keyboard.press("Escape");
    await expect(app.popup).toHaveCount(0);
    await page.keyboard.press("Tab");
    await expect(app.editor).toBeFocused();
    await page.keyboard.press("Escape");
    await page.keyboard.press("Tab");
    await expect(app.editor).not.toBeFocused();
  });
});
