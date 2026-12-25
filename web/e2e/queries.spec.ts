import { BIG, DECIMAL } from "./support/seed.ts";
import { login } from "./support/databases.ts";
import { connected, expect, test } from "./support/fixtures.ts";

test.describe("queries", () => {
  test("run, with timing, and show errors with their hints", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.run("SELECT name, plan, note FROM customers ORDER BY id");
    await expect(app.cell("Olivia")).toBeVisible();
    await expect(app.results).toContainText(/\d+ ms/);
    await expect(app.results).toContainText("Showing 1–3 of 3 rows");
    // NULL reads differently from empty text.
    const nulls = app.grid.getByRole("row").nth(3).getByRole("gridcell");
    await expect(nulls.nth(2)).toHaveText("Pro");
    await expect(nulls.nth(3).locator(".null")).toHaveText("NULL");
    await expect(app.grid.getByRole("row").nth(1).getByRole("gridcell").nth(3)).toHaveText("");

    await app.run("SELECT * FROM no_such_table");
    const error = app.results.getByRole("alert");
    await expect(error).toContainText('relation "no_such_table" does not exist');
    await expect(error).toContainText(/\n.*(check|hint|name)/i);
  });

  test("cancel a long query and keep the session usable", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.run("SELECT pg_sleep(600)");
    await expect(app.results).toContainText("Running...");
    await page.getByRole("button", { name: "Cancel" }).first().click();
    await expect(app.results.getByRole("alert")).toContainText(/cancel/i);
    await app.run("SELECT 41 + 1 AS answer");
    await expect(app.cell("42")).toBeVisible();
  });

  test("show the row limit of a large result in a virtualised grid", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.run("SELECT n, 'row ' || n AS label FROM generate_series(1, 100000) n");
    await expect(app.results).toContainText("Showing 1–1000 of 1000 rows");
    await expect(app.results).toContainText("limited: more rows exist");
    expect(await app.grid.getByRole("row").count()).toBeLessThan(60);

    await app.cell("row 1").click();
    await page.keyboard.press("ControlOrMeta+End");
    await expect(app.cell("row 1000")).toBeVisible();
    await page.keyboard.press("ControlOrMeta+Home");
    await expect(app.cell("row 1")).toBeVisible();
  });

  test("keep big integers and decimals exact, and show long and binary values", async ({
    page,
    server,
    api,
  }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.run("SELECT * FROM extremes");
    await expect(app.cell(BIG)).toBeVisible();
    await expect(app.cell(DECIMAL)).toBeVisible();
    await expect(app.cell("<6 bytes>")).toBeVisible();

    // Binary opens in the viewer, although other cells of this row can be edited.
    await app.cell("<6 bytes>").dblclick();
    const viewer = page.getByRole("dialog");
    await expect(viewer).toContainText("00 ff 10 41 42 43");
    await expect(viewer).toContainText("6 bytes");
    await viewer.getByRole("button", { name: "Done" }).click();
    await expect(viewer).toHaveCount(0);

    await app.grid.getByRole("gridcell", { name: /^long value long/ }).click();
    await app.grid.press("Alt+Enter");
    await expect(viewer).toContainText("4400 characters");
    await page.keyboard.press("Escape");
    await expect(app.grid).toBeFocused();
  });

  test("copy cells and rows", async ({ page, context, server, api }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    const app = await connected(page, server, api, login("postgres", "PG"));
    const clipboard = () => page.evaluate(() => navigator.clipboard.readText());
    await app.run("SELECT id, name, plan FROM customers ORDER BY id");
    await app.cell("Liam").click();
    await page.keyboard.press("ControlOrMeta+c");
    await expect(app.status).toContainText("Copied the cell");
    expect(await clipboard()).toBe("Liam");

    await app.grid.getByRole("checkbox", { name: "Select row 1" }).check();
    await app.grid.getByRole("checkbox", { name: "Select row 2" }).check();
    await app.results.getByRole("button", { name: "Copy" }).click();
    await expect(app.status).toContainText("Copied the ticked rows");
    expect(await clipboard()).toBe("id\tname\tplan\n1\tOlivia\tFree\n2\tLiam\t");
  });

  test("show an unsigned 64-bit number of ClickHouse exactly", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("clickhouse", "CH"));
    await app.run("SELECT * FROM events");
    await expect(app.cell("18446744073709551615")).toBeVisible();
  });
});
