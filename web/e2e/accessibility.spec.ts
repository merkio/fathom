// Every screen in both themes, checked with axe.
import AxeBuilder from "@axe-core/playwright";
import type { Page } from "@playwright/test";
import { login } from "./support/databases.ts";
import { connected, expect, test } from "./support/fixtures.ts";
import { toolsConfig } from "./support/tools.ts";
import { tour } from "./support/tour.ts";

async function check(page: Page, what: string): Promise<void> {
  const found = await new AxeBuilder({ page }).analyze();
  const violations = found.violations.map((v) => ({
    rule: v.id,
    help: v.help,
    nodes: v.nodes.slice(0, 3).map((n) => `${n.target.join(" ")}: ${n.failureSummary ?? ""}`),
  }));
  expect(violations, what).toEqual([]);
}

for (const theme of ["light", "dark"] as const) {
  test.describe(`axe, ${theme} theme`, () => {
    test.use({
      colorScheme: theme,
      config: async ({}, use) => use(toolsConfig()),
      serverEnv: async ({ llm }, use) => use({ FATHOM_OLLAMA_URL: llm.url }),
    });

    test("finds nothing on exports, storage, backups and the AI", async ({ page, server, api, llm }) => {
      test.slow();
      await tour(page, server, api, llm, (name) => check(page, name));
    });

    test("finds nothing on the token page", async ({ page, server }) => {
      await page.goto(`${server.origin}/#token=wrong`);
      await expect(page.getByRole("alert")).toBeVisible();
      await check(page, "token page");
    });

    test("finds nothing on the workbench and its dialogs", async ({ page, server, api }) => {
      const app = await connected(page, server, api, login("postgres", "PG"));
      await app.schemaReady("customers");
      await check(page, "workbench");

      await app.run("SELECT * FROM customers ORDER BY id");
      await expect(app.cell("Olivia")).toBeVisible();
      await app.cell("Olivia").dblclick();
      await check(page, "editing a cell");
      await page.getByRole("textbox", { name: "New value of name" }).fill("Olive");
      await page.keyboard.press("Enter");
      await app.grid.getByRole("checkbox", { name: "Select row 2" }).check();
      await app.results.getByRole("button", { name: "Delete" }).click();
      await app.grid.getByRole("checkbox", { name: "Select row 3" }).check();
      await check(page, "staged changes");

      await app.results.getByRole("button", { name: "Review & apply" }).click();
      await check(page, "review");
      await page.keyboard.press("Escape");
      await app.cell("Emma").click();
      await app.grid.press("Alt+Enter");
      await check(page, "cell viewer");
      await page.keyboard.press("Escape");

      await app.write("");
      await page.keyboard.type("SELECT * FROM cu");
      await expect(app.popup).toBeVisible();
      await check(page, "completion popup");
      await page.keyboard.press("Escape");

      await page.getByRole("button", { name: "Layout" }).click();
      await page.getByRole("checkbox", { name: "History panel" }).check();
      await check(page, "layout menu and history");
      await page.keyboard.press("Escape");

      await app.node("PG").click({ button: "right" });
      await check(page, "context menu");
      await page.getByRole("menuitem", { name: "Edit..." }).click();
      await check(page, "connection form");
      await page.getByRole("tab", { name: "TLS / SSL and options" }).click();
      await check(page, "connection options");
      await page.keyboard.press("Escape");

      await page.getByRole("button", { name: "Manage..." }).click();
      await check(page, "database instances");
      await page.keyboard.press("Escape");

      await app.editor.click();
      await page.keyboard.press("ControlOrMeta+s");
      await check(page, "save query");
      await page.keyboard.press("Escape");

      await app.run("SELECT * FROM nothing_here");
      await expect(app.results.getByRole("alert")).toBeVisible();
      await check(page, "query error");
    });
  });
}
