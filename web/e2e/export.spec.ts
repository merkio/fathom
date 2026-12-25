// Exports to S3: every format with the file's content checked in the bucket, a large one with
// progress and cancel, a reload while it runs, and SQL scripts.
import { address, ADMIN_PASSWORD, login } from "./support/databases.ts";
import { connected, dialog, expect, test, type App } from "./support/fixtures.ts";
import { addStorage, files, read, unfinishedUploads } from "./support/s3.ts";
import { unique } from "./support/api.ts";
import type { Page } from "@playwright/test";

const QUERY = "SELECT id, name, plan FROM customers ORDER BY id";

/** Exports the result on screen through the dialog and returns the file in the bucket. */
async function exportAs(page: Page, app: App, format: string, folder: string): Promise<Buffer> {
  await app.results.getByRole("button", { name: "Export..." }).click();
  const export_ = dialog(page, "Export results");
  await export_.getByRole("radio", { name: format, exact: true }).check();
  await export_.getByLabel("Folder path").fill(format);
  await export_.getByLabel("File name").fill("customers");
  await export_.getByRole("button", { name: "Export", exact: true }).click();
  // The dialog closes once the file is written.
  await expect(export_).toHaveCount(0);
  await expect(app.status).toContainText("Exported 3 row(s) to s3://");
  return read(`${folder}/${format}/customers.${format.toLowerCase()}`);
}

/** Reads a Parquet file with ClickHouse, which did not write it. */
async function parquetRows(content: Buffer): Promise<string> {
  const { host, port } = address("clickhouse");
  const query = new URLSearchParams({
    query: "SELECT * FROM p ORDER BY id FORMAT TSV",
    p_format: "Parquet",
    p_structure: "id Int64, name String, plan Nullable(String)",
    user: "admin",
    password: ADMIN_PASSWORD,
  });
  const form = new FormData();
  form.set("p", new Blob([new Uint8Array(content)]), "p");
  const response = await fetch(`http://${host}:${port}/?${query}`, { method: "POST", body: form });
  return response.text();
}

test.describe("export", () => {
  let folder: string;
  test.beforeEach(async ({ api }) => {
    folder = unique("export");
    await addStorage(api, "Archive", folder);
  });

  test("writes each format with the rows of the query", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.run(QUERY);
    await expect(app.cell("Olivia")).toBeVisible();

    const csv = (await exportAs(page, app, "CSV", folder)).toString();
    expect(csv.replaceAll("\r\n", "\n")).toBe("id,name,plan\n1,Olivia,Free\n2,Liam,\n3,Emma,Pro\n");
    const json = JSON.parse((await exportAs(page, app, "JSON", folder)).toString()) as unknown;
    expect(json).toEqual([
      { id: 1, name: "Olivia", plan: "Free" },
      { id: 2, name: "Liam", plan: null },
      { id: 3, name: "Emma", plan: "Pro" },
    ]);
    const sql = (await exportAs(page, app, "SQL", folder)).toString();
    expect(sql.match(/INSERT INTO/g)).toHaveLength(3);
    expect(sql).toContain("'Olivia'");
    expect(sql).toContain("NULL");
    const parquet = await exportAs(page, app, "Parquet", folder);
    expect(parquet.subarray(0, 4).toString()).toBe("PAR1");
    expect(await parquetRows(parquet)).toBe("1\tOlivia\tFree\n2\tLiam\t\\N\n3\tEmma\tPro\n");
    expect(await files(folder)).toHaveLength(4);

    // An existing file is never overwritten.
    await app.results.getByRole("button", { name: "Export..." }).click();
    const again = dialog(page, "Export results");
    await again.getByRole("radio", { name: "CSV" }).check();
    await again.getByLabel("Folder path").fill("CSV");
    await again.getByLabel("File name").fill("customers");
    await again.getByRole("button", { name: "Export", exact: true }).click();
    await expect(again.getByRole("alert")).toContainText("already exists");
  });

  test("writes the ticked rows, and only the rows on screen of a statement that writes", async ({
    page,
    server,
    api,
  }) => {
    const table = unique("t");
    await api.execute(
      await api.save(login("postgres", "Setup", { database: "scratch" })),
      `CREATE TABLE ${table} (id int PRIMARY KEY)`,
    );
    const app = await connected(page, server, api, login("postgres", "PG", { database: "scratch" }));
    await app.run(`INSERT INTO ${table} VALUES (1), (2), (3) RETURNING id`);
    await expect(app.cell("3")).toBeVisible();
    await app.results.getByRole("button", { name: "Export..." }).click();
    const export_ = dialog(page, "Export results");
    await expect(export_).toContainText("does more than read");
    await expect(export_.getByRole("radio", { name: /^All/ })).toHaveCount(0);
    await export_.getByLabel("File name").fill("screen");
    await export_.getByRole("button", { name: "Export", exact: true }).click();
    await expect(export_).toHaveCount(0);
    expect((await read(`${folder}/screen.csv`)).toString().trim().split(/\r?\n/)).toEqual(["id", "1", "2", "3"]);

    await app.grid.getByRole("checkbox", { name: "Select row 2" }).check();
    await app.results.getByRole("button", { name: "Export..." }).click();
    await export_.getByRole("radio", { name: /^Selected rows \(1\)/ }).check();
    await export_.getByLabel("File name").fill("ticked");
    await export_.getByRole("button", { name: "Export 1 rows" }).click();
    await expect(export_).toHaveCount(0);
    expect((await read(`${folder}/ticked.csv`)).toString().trim().split(/\r?\n/)).toEqual(["id", "2"]);
    // Nothing was inserted a second time.
    await app.run(`SELECT count(*) AS n FROM ${table}`);
    await expect(app.cell("3")).toBeVisible();
  });

  test("writes tables picked in the explorer, one file each", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG"));
    await app.schemaReady("customers");
    await app.node("customers").locator(".label").click({ modifiers: ["ControlOrMeta"] });
    await app.node("orders").locator(".label").click({ modifiers: ["ControlOrMeta"] });
    await app.node("orders").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Export 2 tables..." }).click();
    const export_ = dialog(page, "Export 2 tables");
    await expect(export_.getByRole("list", { name: "Files that will be written" })).toContainText("orders.csv");
    await export_.getByRole("button", { name: "Export 2 tables" }).click();
    await expect(export_).toHaveCount(0);
    expect(await files(folder)).toEqual([`${folder}/customers.csv`, `${folder}/orders.csv`]);
    expect((await read(`${folder}/orders.csv`)).toString()).toContain("9.50");
  });

  /** About 4 GB: long enough to watch, cancel and come back to. */
  const LARGE = "SELECT generate_series(1, 20000000) AS i, repeat('x', 200) AS pad";

  async function startLarge(page: Page, app: App): Promise<void> {
    await app.run(LARGE);
    await expect(app.cell("1")).toBeVisible();
    await app.results.getByRole("button", { name: "Export..." }).click();
    const export_ = dialog(page, "Export results");
    await export_.getByLabel("File name").fill("large");
    await export_.getByRole("button", { name: "Export", exact: true }).click();
    // Progress, once parts of the file are on their way.
    await expect(export_).toContainText(/[1-9]\d* rows, \d+(\.\d+)? (MB|GB)/, { timeout: 30_000 });
  }

  async function nothingLeft(): Promise<void> {
    await expect.poll(() => files(folder)).toEqual([]);
    await expect.poll(async () => (await unfinishedUploads()).filter((f) => f.includes(folder))).toEqual([]);
  }

  test("shows the progress of a large export, and cancel leaves nothing behind", async ({ page, server, api }) => {
    test.slow();
    const app = await connected(page, server, api, login("postgres", "PG"));
    await startLarge(page, app);
    const export_ = dialog(page, "Export results");
    await export_.getByRole("button", { name: "Cancel export" }).click();
    await expect(app.status).toContainText("cancelled");
    await nothingLeft();
  });

  test("goes on across a reload and can be cancelled from the jobs list", async ({ page, server, api }) => {
    test.slow();
    const app = await connected(page, server, api, login("postgres", "PG"));
    await startLarge(page, app);
    await page.reload();
    await page.getByRole("button", { name: "1 running" }).click();
    const jobs = dialog(page, "Jobs");
    await expect(jobs).toContainText("large.csv");
    const progress = jobs.getByText(/rows, /);
    const before = await progress.textContent();
    await expect(progress).not.toHaveText(before!);
    await jobs.getByRole("button", { name: /^Cancel / }).click();
    await expect(jobs).toContainText("Cancelled; no file was written");
    await nothingLeft();
  });

  test("saves a script to storage, opens it without running it, and deletes it when confirmed", async ({
    page,
    server,
    api,
  }) => {
    const table = unique("s");
    const app = await connected(page, server, api, login("postgres", "PG", { database: "scratch" }));
    const script = `CREATE TABLE ${table} (id int);`;
    await app.write(script);
    await page.getByRole("button", { name: "Save to storage" }).click();
    const save = dialog(page, "Save to storage");
    await save.getByLabel("Folder path").fill("queries");
    await save.getByLabel("File name").fill("make-table");
    await save.getByRole("button", { name: "Save", exact: true }).click();
    await expect(app.status).toContainText("Saved the script to s3://");
    expect((await read(`${folder}/queries/make-table.sql`)).toString()).toBe(script);

    await app.write("");
    await page.getByRole("button", { name: "Open from storage" }).click();
    const open = dialog(page, "Open from storage");
    await open.getByRole("searchbox", { name: "Filter by name" }).fill("make");
    await open.getByRole("button", { name: "queries/make-table.sql", exact: true }).click();
    await expect(open).toHaveCount(0);
    await expect(app.status).toContainText("it was not run");
    await expect(app.editor).toHaveText(script);
    await expect(page.getByRole("tab", { name: /make-table\.sql/ })).toHaveAttribute("aria-selected", "true");
    await app.run(`SELECT count(*) AS n FROM information_schema.tables WHERE table_name = '${table}'`);
    await expect(app.cell("0")).toBeVisible();

    await page.getByRole("button", { name: "Open from storage" }).click();
    await open.getByRole("button", { name: "Delete queries/make-table.sql" }).click();
    await open.getByRole("button", { name: "Keep" }).click();
    expect(await files(folder)).toHaveLength(1);
    await open.getByRole("button", { name: "Delete queries/make-table.sql" }).click();
    await open.getByRole("button", { name: "Delete", exact: true }).click();
    await expect(open).toContainText("No .sql files here.");
    expect(await files(folder)).toEqual([]);
  });
});
