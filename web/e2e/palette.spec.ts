// The command palette, the keyboard shortcuts (also the server's own from fathom.toml) and the
// settings.
import { login } from "./support/databases.ts";
import { command, connected, dialog, expect, test } from "./support/fixtures.ts";

test("the palette runs commands, switches panels and opens a table without running it", async ({
  page,
  server,
  api,
}) => {
  const app = await connected(page, server, api, login("postgres", "PG"));
  await app.schemaReady("customers");
  await app.editor.click();
  await page.keyboard.press("ControlOrMeta+k");
  const palette = dialog(page, "Command palette");
  const search = palette.getByRole("combobox");
  await expect(search).toBeFocused();
  await search.fill("custom");
  await expect(palette.getByRole("option", { name: /^customers/ })).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(palette).toHaveCount(0);
  await expect(app.editor).toHaveText('SELECT * FROM "public"."customers" LIMIT 100;');
  await expect(app.results).toContainText("Run a query to see results");

  await command(page, "theme dark");
  await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
  await command(page, "Explorer");
  await expect(page.getByRole("navigation", { name: "Explorer" })).toHaveCount(0);

  // The palette closes by its own shortcut, and Esc.
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.press("ControlOrMeta+k");
  await expect(palette).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.press("Escape");
  await expect(palette).toHaveCount(0);
});

test("the shortcuts act in the editor and outside it", async ({ page, server, api }) => {
  const app = await connected(page, server, api, login("postgres", "PG"));
  await app.schemaReady("customers");
  const explorer = page.getByRole("navigation", { name: "Explorer" });
  const side = page.getByRole("complementary", { name: "History and AI assistant" });
  await app.editor.click();
  await page.keyboard.press("Alt+Shift+Digit1");
  await expect(explorer).toHaveCount(0);
  await page.keyboard.press("Alt+Shift+Digit1");
  await expect(explorer).toBeVisible();
  await page.keyboard.press("Alt+Shift+H");
  await expect(side).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Shift+F");
  await expect(explorer).toHaveCount(0);
  await expect(side).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+Shift+L");
  await expect(explorer).toBeVisible();

  await app.run("SELECT id FROM customers ORDER BY id");
  await expect(app.cell("3")).toBeVisible();
  await page.keyboard.press("ControlOrMeta+Shift+E");
  await expect(dialog(page, "Export results")).toBeVisible();
  // A dialog owns the keyboard.
  await page.keyboard.press("Alt+Shift+Digit1");
  await page.keyboard.press("Escape");
  await expect(explorer).toBeVisible();
});

test("settings change the theme and the editor", async ({ page, server, api }) => {
  await connected(page, server, api, login("postgres", "PG"));
  await command(page, "settings");
  const settings = dialog(page, "Settings");
  await settings.getByRole("radio", { name: "Light" }).check();
  await expect(page.locator("html")).toHaveAttribute("data-theme", "light");
  await settings.getByRole("checkbox", { name: "Underline unknown names" }).uncheck();
  await settings.getByRole("button", { name: "Done" }).click();
  await page.reload();
  await command(page, "settings");
  await expect(settings.getByRole("radio", { name: "Light" })).toBeChecked();
  await expect(settings.getByRole("checkbox", { name: "Underline unknown names" })).not.toBeChecked();
});

test.describe("with [keys] in the server's fathom.toml", () => {
  test.use({ config: '[keys]\nrun_query = "Alt+R"\nexport_data = "none"\ntoggle_results = "Ctrl+Banana"\n' });

  test("the shortcuts are the server's, and mistakes are said", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.write("SELECT 4321 AS n");
    await page.keyboard.press("ControlOrMeta+Enter");
    await expect(app.results).toContainText("Run a query to see results");
    await page.keyboard.press("Alt+R");
    await expect(app.cell("4321")).toBeVisible();
    await expect(page.getByRole("button", { name: /^Run query/ })).toContainText("Alt+R");

    await command(page, "keyboard shortcuts");
    const shortcuts = dialog(page, "Keyboard shortcuts");
    await expect(shortcuts.getByRole("row", { name: /^Run query/ })).toContainText("Alt+R");
    await expect(shortcuts.getByRole("row", { name: /^Export results/ })).toContainText("not assigned");
    await expect(shortcuts).toContainText("unknown key `Banana`");
  });
});
