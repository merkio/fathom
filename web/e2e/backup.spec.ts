// Backup to S3 and restore into a new database, for PostgreSQL, MySQL and ClickHouse, with the
// data compared; overwriting only with the name typed; a damaged backup refused. Also run once
// against the container image (FATHOM_E2E_IMAGE).
import type { Page } from "@playwright/test";
import type { Value } from "../../backends/protocol/typescript/protocol.ts";
import { unique, type Api } from "./support/api.ts";
import { login, type Engine } from "./support/databases.ts";
import { App, dialog, expect, test } from "./support/fixtures.ts";
import { addStorage, files, read, write } from "./support/s3.ts";
import { toolsConfig } from "./support/tools.ts";

interface Case {
  engine: Engine;
  /** Statements that fill the database `db`. */
  fill: (db: string) => string[];
  /** Reads back everything that was put in. */
  dump: (db: string) => string[];
  change: (db: string) => string;
}

const cases: Case[] = [
  {
    engine: "postgres",
    fill: () => [
      "CREATE TABLE people (id int PRIMARY KEY, name text NOT NULL, note text, amount numeric(30,10), raw bytea)",
      "INSERT INTO people VALUES (1, 'Zoë', E'two\\nlines', 12345678901234567890.0000000001, '\\x00ff'), (2, 'O''Hara', NULL, NULL, '')",
      "CREATE VIEW names AS SELECT name FROM people",
    ],
    dump: () => ["SELECT * FROM people ORDER BY id", "SELECT * FROM names ORDER BY 1"],
    change: () => "DELETE FROM people WHERE id = 1",
  },
  {
    engine: "mysql",
    fill: (db) => [
      `CREATE TABLE ${db}.people (id int PRIMARY KEY, name text NOT NULL, note text, amount decimal(30,10), raw blob)`,
      `INSERT INTO ${db}.people VALUES (1, 'Zoë', 'two\\nlines', 12345678901234567890.0000000001, x'00ff'), (2, 'O''Hara', NULL, NULL, '')`,
      `CREATE VIEW ${db}.names AS SELECT name FROM ${db}.people`,
    ],
    dump: (db) => [`SELECT * FROM ${db}.people ORDER BY id`, `SELECT * FROM ${db}.names ORDER BY 1`],
    change: (db) => `DELETE FROM ${db}.people WHERE id = 1`,
  },
  {
    engine: "clickhouse",
    fill: (db) => [
      `CREATE TABLE ${db}.people (id UInt64, name String, note Nullable(String), amount Decimal(38,10)) ENGINE = MergeTree ORDER BY id`,
      `INSERT INTO ${db}.people VALUES (18446744073709551615, 'Zoë', 'two\\nlines', 12345678901234567890.0000000001), (2, 'O''Hara', NULL, 0)`,
      `CREATE VIEW ${db}.names AS SELECT name FROM ${db}.people`,
    ],
    dump: (db) => [`SELECT * FROM ${db}.people ORDER BY id`, `SELECT * FROM ${db}.names ORDER BY 1`],
    change: (db) => `TRUNCATE TABLE ${db}.people`,
  },
];

/** A connection to manage databases with, and one into each database (PostgreSQL needs it). */
class Server_ {
  private constructor(
    private readonly api: Api,
    private readonly engine: Engine,
    readonly admin: string,
  ) {}

  static async of(api: Api, engine: Engine): Promise<Server_> {
    const database = engine === "postgres" ? "scratch" : "shop";
    return new Server_(api, engine, await api.save(login(engine, `Admin ${engine}`, { database })));
  }

  private async into(db: string): Promise<string> {
    if (this.engine !== "postgres") return this.admin;
    return this.api.save(login(this.engine, `In ${db} ${unique("c")}`, { database: db }));
  }

  async run(db: string, statements: string[]): Promise<Value[][][]> {
    const connection = await this.into(db);
    const results: Value[][][] = [];
    for (const text of statements) results.push((await this.api.execute(connection, text)).rows);
    return results;
  }
}

/** Ticks only `db` in the backup dialog and waits for the backup. */
async function backUp(page: Page, app: App, connection: string, db: string): Promise<void> {
  await app.instance(connection).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Back up..." }).click();
  const backup = dialog(page, "Back up databases");
  const boxes = backup.getByRole("group", { name: "Databases" }).getByRole("checkbox");
  await expect(boxes.first()).toBeVisible();
  for (const box of await boxes.all()) if (await box.isChecked()) await box.uncheck();
  await backup.getByRole("checkbox", { name: db, exact: true }).check();
  // What the server says about the ticked database.
  await expect(backup.getByRole("group", { name: "Contents" })).toBeVisible();
  await expect(backup).not.toContainText("Asking the server");
  await backup.getByRole("button", { name: "Back up", exact: true }).click();
  const jobs = dialog(page, "Jobs");
  await expect(jobs).toContainText("Backed up:", { timeout: 60_000 });
  await jobs.getByRole("button", { name: "Close" }).last().click();
}

async function openRestore(page: Page, app: App, connection: string, db: string) {
  await app.instance(connection).click({ button: "right" });
  await page.getByRole("menuitem", { name: "Restore a backup..." }).click();
  const restore = dialog(page, "Restore a backup");
  await restore.getByRole("radio", { name: new RegExp(`\\b${db}\\b`) }).check();
  return restore;
}

/** Waits for the newest job, closing the jobs list again. */
async function finished(page: Page, app: App, expected: RegExp | string): Promise<void> {
  await expect(app.status).toContainText(expected, { timeout: 60_000 });
}

test.describe("backup and restore", () => {
  test.use({ config: async ({}, use) => use(toolsConfig()) });

  for (const { engine, fill, dump, change } of cases) {
    test(`${engine}: into a new database, over it with its name typed, never from a damaged file`, async ({
      page,
      server,
      api,
    }) => {
      test.slow();
      const folder = unique("backup");
      await addStorage(api, "Backups", folder);
      const db = unique("src");
      const at = await Server_.of(api, engine);
      await api.execute(at.admin, `CREATE DATABASE ${db}`);
      await at.run(db, fill(db));
      const original = await at.run(db, dump(db));

      const name = `Admin ${engine}`;
      const app = new App(page);
      await app.goto(server);
      await app.connect(name);
      await backUp(page, app, name, db);
      const [data, manifest] = (await files(folder)).sort((a) => (a.endsWith("manifest.json") ? 1 : -1));
      expect(manifest).toMatch(new RegExp(`/${db}/.+/manifest\\.json$`));
      expect((await read(data!)).length).toBeGreaterThan(0);

      // Into a new database: the name suggested is free.
      let restore = await openRestore(page, app, name, db);
      const copy = `${db}_restored`;
      await expect(restore.getByLabel("Database name")).toHaveValue(copy);
      await restore.getByRole("button", { name: "Review restore" }).click();
      await expect(restore).toContainText("nothing has changed yet");
      await restore.getByRole("button", { name: "Restore", exact: true }).click();
      await finished(page, app, `Restored into \`${copy}\``);
      await expect(restore).toHaveCount(0);
      // ClickHouse and MySQL name their database in the statements.
      expect(await at.run(copy, dump(copy))).toEqual(original);

      // Over it: refused without the name, also as a raw message.
      await at.run(copy, [change(copy)]);
      const changed = await at.run(copy, dump(copy));
      expect(changed).not.toEqual(original);
      restore = await openRestore(page, app, name, db);
      await restore.getByRole("radio", { name: "An existing database" }).check();
      await restore.getByLabel("Database name").fill(copy);
      await restore.getByRole("button", { name: "Review restore" }).click();
      const go = restore.getByRole("button", { name: "Restore", exact: true });
      await expect(go).toBeDisabled();
      await restore.getByLabel(`Type \`${copy}\` to go on:`).fill(`${copy}x`);
      await expect(go).toBeDisabled();

      api.send("LoadBackupHistory");
      const history = await api.event<{ Ok: { path: string }[] }>("BackupHistory");
      for (const confirmation of [null, "wrong"]) {
        const job = Math.floor(Math.random() * 1e12);
        api.send({
          StartRestore: {
            job,
            request: {
              destination: "Backups",
              path: history.Ok[0]!.path,
              connection: at.admin,
              database: copy,
              mode: "Existing",
              confirmation,
              owners: false,
            },
          },
        });
        const ended = await api.event<{ job: number; outcome: { Failed?: string } }>(
          "RestoreFinished",
          (e) => e.job === job,
        );
        expect(ended.outcome.Failed).toContain(copy);
      }
      expect(await at.run(copy, dump(copy))).toEqual(changed);

      await restore.getByLabel(`Type \`${copy}\` to go on:`).fill(copy);
      await go.click();
      await finished(page, app, `Restored into \`${copy}\``);
      expect(await at.run(copy, dump(copy))).toEqual(original);

      // A damaged file is refused before anything is changed.
      const bytes = await read(data!);
      bytes[Math.floor(bytes.length / 2)]! ^= 0xff;
      await write(data!, bytes);
      restore = await openRestore(page, app, name, db);
      const never = `${db}_never`;
      await restore.getByLabel("Database name").fill(never);
      await restore.getByRole("button", { name: "Review restore" }).click();
      await restore.getByRole("button", { name: "Restore", exact: true }).click();
      await expect(restore.getByRole("alert")).toContainText(/checksum|damaged|does not match/i, {
        timeout: 60_000,
      });
      api.send({ LoadBackupOptions: { connection: at.admin, database: never } });
      const [databases] = await at.run(
        db,
        [
          engine === "postgres"
            ? `SELECT count(*) FROM pg_database WHERE datname = '${never}'`
            : engine === "mysql"
              ? `SELECT count(*) FROM information_schema.schemata WHERE schema_name = '${never}'`
              : `SELECT count() FROM system.databases WHERE name = '${never}'`,
        ],
      );
      expect(JSON.stringify(databases)).toContain('"0"');

      // Delete the backup from the dialog, after a confirmation.
      await restore.getByRole("button", { name: "Delete..." }).click();
      await restore.getByRole("button", { name: "Delete backup" }).click();
      await expect(restore).toContainText("There are no backups here yet.");
      expect(await files(folder)).toEqual([]);
    });
  }
});
