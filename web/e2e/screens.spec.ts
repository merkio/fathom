// Screenshots of every screen in both themes and two sizes, to look at by eye:
//   FATHOM_SCREENSHOTS=1 pnpm e2e screens
// They are written to web/screenshots/ and are not compared.
import type { Page } from "@playwright/test";
import { login } from "./support/databases.ts";
import { App, expect, test } from "./support/fixtures.ts";
import { toolsConfig } from "./support/tools.ts";
import { tour } from "./support/tour.ts";

test.skip(!process.env.FATHOM_SCREENSHOTS, "screenshots are taken on request");

for (const theme of ["light", "dark"] as const) {
  for (const [width, height] of [
    [1280, 800],
    [1920, 1080],
  ] as const) {
    test.describe(`${theme} ${width}`, () => {
      test.use({
        colorScheme: theme,
        viewport: { width, height },
        config: async ({}, use) => use(toolsConfig()),
        serverEnv: async ({ llm }, use) => use({ FATHOM_OLLAMA_URL: llm.url }),
      });

      test("screens of the rest", async ({ page, server, api, llm }) => {
        test.slow();
        await tour(page, server, api, llm, async (name) => {
          await page.screenshot({ path: `screenshots/${theme}-${width}-x-${name}.png` });
        });
      });

      test("screens", async ({ page, server, api }) => {
        const shot = async (p: Page, name: string) =>
          p.screenshot({ path: `screenshots/${theme}-${width}-${name}.png` });
        const app = new App(page);
        await page.goto(server.origin);
        await expect(page.getByLabel("Access token")).toBeVisible();
        await shot(page, "01-token");
        await app.goto(server);
        await shot(page, "02-empty");
        await page.getByRole("button", { name: "Add a database instance" }).last().click();
        await shot(page, "03-new-connection");
        await page.getByRole("tab", { name: "TLS / SSL and options" }).click();
        await shot(page, "04-new-connection-options");
        await page.keyboard.press("Escape");

        await api.save(login("postgres", "Analytics"));
        await api.save(login("mysql", "Shop MySQL"));
        await api.save(login("clickhouse", "Events", { readOnly: true }));
        await page.reload();
        await app.connect("Analytics");
        await app.node("customers").locator(".twisty").click();
        await app.run(
          "-- everything that can be shown\nSELECT c.id, c.name, c.plan, c.note, o.total, o.created_at\nFROM customers c LEFT JOIN orders o ON o.customer_id = c.id\nWHERE c.id > 0\nORDER BY c.id",
        );
        await expect(app.cell("Olivia")).toBeVisible();
        await shot(page, "05-results");

        await app.run("SELECT id, name, plan FROM customers ORDER BY id");
        await app.cell("Olivia").dblclick();
        await page.getByRole("textbox", { name: "New value of name" }).fill("Olive");
        await page.keyboard.press("Enter");
        await app.grid.getByRole("checkbox", { name: "Select row 2" }).check();
        await app.results.getByRole("button", { name: "Delete" }).click();
        await app.grid.getByRole("checkbox", { name: "Select row 3" }).check();
        await shot(page, "06-staged");
        await app.results.getByRole("button", { name: "Review & apply" }).click();
        await shot(page, "07-review");
        await page.keyboard.press("Escape");
        await app.database.selectOption("empty_db");
        await shot(page, "08-switch");
        await page.keyboard.press("Escape");

        await app.run("SELECT * FROM extremes");
        await app.grid.getByRole("gridcell", { name: /^long value/ }).click();
        await app.grid.press("Alt+Enter");
        await shot(page, "09-cell-viewer");
        await page.keyboard.press("Escape");
        await app.cell("<6 bytes>").click({ button: "right" });
        await shot(page, "10-cell-menu");
        await page.keyboard.press("Escape");

        await app.write("SELECT * FROM customers c\nJOIN ");
        await page.keyboard.press("Control+Space");
        await expect(app.popup).toBeVisible();
        await shot(page, "11-completion");
        await page.keyboard.press("Escape");
        await app.write("");
        await page.keyboard.type("SELECT substring(name, ");
        await shot(page, "12-signature");
        await app.write("SELECT emial FROM customers");
        await app.run("SELECT emial FROM customers");
        await expect(app.results.getByRole("alert")).toBeVisible();
        await shot(page, "13-error");

        await page.getByRole("button", { name: "Layout" }).click();
        await page.getByRole("checkbox", { name: "History panel" }).check();
        await shot(page, "14-layout-history");
        await page.keyboard.press("Escape");
        await app.write("SELECT 1");
        await page.keyboard.press("ControlOrMeta+s");
        await shot(page, "15-save");
        await page.getByRole("dialog").getByLabel("Name").fill("Monthly revenue");
        await page.keyboard.press("Enter");
        await page.getByRole("button", { name: "New query tab" }).click();

        await app.node("Analytics").click({ button: "right" });
        await shot(page, "16-instance-menu");
        await page.keyboard.press("Escape");
        await page.getByRole("button", { name: "Manage..." }).click();
        await shot(page, "17-instances");
        await page.keyboard.press("Escape");
        await page.getByRole("checkbox", { name: "All databases" }).check();
        await app.instance("Shop MySQL").locator(".label").click();
        await expect(app.status).toContainText("Connected to `Shop MySQL`");
        await app.instance("Events").locator(".label").click();
        await expect(app.status).toContainText("Connected to `Events`");
        await shot(page, "18-three-servers");

        await server.kill();
        await expect(page.getByRole("alert").filter({ hasText: "Reconnecting" })).toBeVisible();
        await shot(page, "19-lost");
      });
    });
  }
}
