// Ported from `presenter/tests/export.rs` and `scripts.rs`.
import type { DestinationInfo, ExportOutcome, Listing } from "@protocol";
import { describe, expect, it } from "vitest";
import { exportKey, tableFiles } from "@/lib/paths";
import { sizeLabel } from "@/lib/format";
import { useExport } from "@/stores/export";
import { useJobs } from "@/stores/jobs";
import { useScripts } from "@/stores/scripts";
import { useStorage } from "@/stores/storage";
import { connected, customersResult, named, names, result, setup, type Harness } from "./harness";

export const destinations = (): DestinationInfo[] => [
  { name: "Local exports", kind: "local", location: "/tmp/x", editable: false, settings: {} },
  { name: "Analytics archive", kind: "s3", location: "s3://acme/", editable: true, settings: { bucket: "acme" } },
];

function listed(h: Harness, items = destinations(), problems: string[] = []) {
  h.handle({ Destinations: { items, problems, kinds: ["s3", "local"] } });
}

/** A connected tab that ran `sql`, with two destinations. */
function ran(sql: string, rows = customersResult()) {
  const c = connected();
  listed(c.h);
  c.h.w.setText(c.tab, sql);
  c.h.w.run(c.tab);
  c.h.handle({ QueryFinished: { tab: c.tab, result: { Ok: rows } } });
  c.h.take();
  return { ...c, ex: useExport(), jobs: useJobs() };
}

const exports = (h: Harness) => named(h.take(), "StartExport");
const done = (location: string, rows: number, truncated = false): ExportOutcome => ({
  Done: { location, rows: String(rows), bytes: "1", truncated },
});

describe("export", () => {
  it("sends the statement that ran to the chosen destination", () => {
    const { h, tab, ex, jobs } = ran("select * from customers");
    h.w.tab(tab)!.text = "something else";
    ex.format = "Sql";
    ex.name = "customers";
    ex.folder = "exports/today";
    ex.openDialog();
    ex.chooseDestination("Analytics archive");
    ex.chooseDestination("not configured");
    ex.start();
    expect(exports(h)).toMatchObject([
      {
        source: { Query: "select * from customers" },
        destination: "Analytics archive",
        folder: "exports/today",
        name: "customers",
        format: "Sql",
        confirmed: false,
      },
    ]);
    expect(jobs.active).toBe(1);
    expect(jobs.list[0]!.file).toBe("exports/today/customers.sql");
    // A second click while the first runs does nothing.
    ex.start();
    expect(h.take()).toEqual([]);
  });

  it("sends exactly the ticked rows, and nothing when none are ticked", () => {
    const { h, tab, ex } = ran("select * from customers");
    ex.openDialog();
    ex.selectedOnly = true;
    ex.start();
    expect(h.take()).toEqual([]);
    expect(h.server.status?.text).toContain("No rows");
    h.w.tab(tab)!.grid.selected.add(1);
    ex.start();
    const source = exports(h)[0]!.source;
    expect(source).toMatchObject({ Rows: { rows: [customersResult().rows[1]], truncated: false } });
  });

  it("needs a result and a destination", () => {
    const { h, tab } = connected();
    const ex = useExport();
    ex.openDialog();
    expect(ex.dialogOpen).toBe(false);
    h.w.setText(tab, "select 1");
    h.w.run(tab);
    h.handle({ QueryFinished: { tab, result: { Ok: result(1) } } });
    h.take();
    ex.openDialog();
    ex.start();
    expect(h.take()).toEqual([]);
    expect(h.server.status?.text).toContain("Choose a destination");
  });

  it("offers only the rows on screen for a statement that writes", () => {
    for (const sql of [
      "DELETE FROM t RETURNING *",
      "INSERT INTO t (a) VALUES (1) RETURNING *",
      "WITH d AS (DELETE FROM t RETURNING *) SELECT * FROM d",
    ]) {
      const { h, ex } = ran(sql);
      ex.openDialog();
      expect(ex.rerun).toMatchObject({ Refused: expect.stringContaining("rows on screen") as string });
      expect(ex.onScreen).toBe(true);
      expect(ex.canRerun()).toBe(false);
      // Even if a view asked for a rerun, the rows of the grid are sent.
      ex.onScreen = false;
      ex.confirmRerun = true;
      ex.start();
      expect(exports(h)).toMatchObject([{ confirmed: false, source: { Rows: {} } }]);
    }
  });

  it("asks each time before running again what it cannot understand", () => {
    const sql = "SELECT * FROM t SOMETHING UNHEARD OF (";
    const { h, ex, jobs } = ran(sql);
    ex.openDialog();
    expect(ex.rerun).toHaveProperty("NeedsConfirmation");
    ex.start();
    expect(exports(h)).toEqual([]);
    expect(ex.error).toContain("again");
    ex.confirmRerun = true;
    ex.start();
    expect(exports(h)).toMatchObject([{ source: { Query: sql }, confirmed: true }]);
    h.handle({ ExportFinished: { job: jobs.list[0]!.id, outcome: done("x", 1) } });
    ex.openDialog();
    expect(ex.confirmRerun).toBe(false);
    ex.onScreen = true;
    ex.start();
    expect(exports(h)).toMatchObject([{ source: { Rows: {} }, confirmed: false }]);
  });

  it("closes the dialog on success only and says what happened", () => {
    const { h, ex, jobs } = ran("select 1");
    ex.openDialog();
    ex.name = "x";
    ex.start();
    const first = jobs.list[0]!.id;
    h.handle({ ExportFinished: { job: first, outcome: { Failed: "`x.csv` already exists" } } });
    expect(ex.dialogOpen).toBe(true);
    expect(ex.watching).toEqual([]);
    expect(ex.name).toBe("x");
    expect(ex.error).toBe("`x.csv` already exists");
    ex.start();
    h.handle({ ExportFinished: { job: jobs.list[1]!.id, outcome: done("s3://acme/out.csv", 42) } });
    expect(ex.dialogOpen).toBe(false);
    expect(ex.name).toBe("");
    expect(h.server.status?.text).toBe("Exported 42 row(s) to s3://acme/out.csv");
    ex.openDialog();
    ex.start();
    h.handle({ ExportFinished: { job: jobs.list[2]!.id, outcome: done("big", 100, true) } });
    expect(h.server.status?.text).toContain("more rows exist");
  });

  it("shows progress, keeps running when the dialog is closed, and cancels", () => {
    const { h, ex, jobs } = ran("select 1");
    ex.openDialog();
    ex.start();
    const job = jobs.list[0]!;
    h.handle({ ExportStarted: { job: job.id, holds_session: false } });
    h.handle({ ExportProgress: { job: job.id, rows: "5", bytes: "100" } });
    expect(jobs.list[0]).toMatchObject({ rows: 5, bytes: 100, state: { kind: "running" } });
    ex.close();
    expect(jobs.active).toBe(1);
    jobs.cancel(job.id);
    jobs.cancel(job.id);
    expect(named(h.take(), "CancelExport")).toEqual([job.id]);
    expect(jobs.list[0]!.state.kind).toBe("cancelling");
    h.handle({ ExportFinished: { job: job.id, outcome: "Cancelled" } });
    expect(jobs.active).toBe(0);
    jobs.clearFinished();
    expect(jobs.list).toEqual([]);
  });

  it("says when it runs in the tab's session", () => {
    const { h, tab, ex, jobs } = ran("select 1");
    ex.openDialog();
    ex.start();
    h.handle({ ExportStarted: { job: jobs.list[0]!.id, holds_session: true } });
    expect(h.server.status?.text).toContain("own session");
    h.w.run(tab);
    expect(h.server.status?.text).toContain("Waiting for the export");
  });

  it("exports picked tables as one file each, and another table alone", () => {
    const { h, session } = connected();
    listed(h);
    const ex = useExport();
    const jobs = useJobs();
    ex.togglePicked(session, "public", "orders");
    ex.togglePicked(session, "audit", "orders");
    ex.togglePicked(session, "public", "odd/name");
    ex.togglePicked(session, "public", "gone");
    ex.togglePicked(session, "public", "gone");
    expect(ex.tableCount(session, "public", "orders")).toBe(3);
    expect(ex.tableCount(session, "public", "customers")).toBe(1);

    ex.exportTables(session, "public", "customers");
    ex.start();
    expect(exports(h)).toMatchObject([
      { source: { Table: { schema: "public", table: "customers" } }, name: "customers.csv", tab: null },
    ]);
    expect(ex.picked).toHaveLength(3);
    h.handle({ ExportFinished: { job: jobs.list[0]!.id, outcome: done("a", 1) } });

    ex.exportTables(session, "public", "orders");
    ex.folder = "dump";
    ex.format = "Json";
    expect(ex.files()).toEqual(["public.orders.json", "audit.orders.json", "odd_name.json"]);
    ex.start();
    expect(exports(h).map((c) => c.name)).toEqual(ex.files());
    expect(ex.picked).toEqual([]);
    const ids = jobs.list.slice(1).map((j) => j.id);
    h.handle({ ExportFinished: { job: ids[0]!, outcome: done("a", 1) } });
    h.handle({ ExportFinished: { job: ids[1]!, outcome: { Failed: "boom" } } });
    expect(ex.watching).toHaveLength(3);
    h.handle({ ExportFinished: { job: ids[2]!, outcome: done("c", 1) } });
    expect(ex.dialogOpen).toBe(true);
    expect(ex.error).toBe("dump/audit.orders.json: boom");

    ex.togglePicked(session, "public", "orders");
    h.handle({ Disconnected: session });
    expect(ex.picked).toEqual([]);
  });

  it("drops a destination that disappears from the choice", () => {
    const { h, ex } = ran("select 1");
    ex.openDialog();
    ex.chooseDestination("Analytics archive");
    listed(h, destinations().slice(0, 1), ["bad entry"]);
    expect(ex.destination).toBeNull();
    expect(useStorage().problems).toEqual(["bad entry"]);
  });
});

describe("jobs of an earlier page", () => {
  const info = (job: number) => ({
    job,
    kind: "Export" as const,
    connection: crypto.randomUUID(),
    database: null,
    destination: "Archive",
    label: "a.csv",
    rows: "10",
    bytes: "20",
    total: null,
    phase: null,
  });

  it("are listed and follow their events, and can be cancelled", () => {
    const h = setup();
    const jobs = useJobs();
    h.handle({
      Jobs: [
        { ...info(1), status: { Running: { holds_session: false } } },
        { ...info(2), status: { Restored: { Cancelled: "half of it is there" } } },
        { ...info(3), status: { BackedUp: { Done: { path: "p", location: "l", size: "9", warnings: ["w"] } } } },
      ],
    });
    expect(jobs.list.map((j) => j.state.kind)).toEqual(["running", "cancelled", "done"]);
    expect(jobs.list[1]!.note).toBe("half of it is there");
    expect(jobs.list[2]).toMatchObject({ note: "w", state: { done: { location: "l", bytes: 9 } } });
    h.handle({ Jobs: [{ ...info(1), status: "Queued" }] });
    expect(jobs.list).toHaveLength(3);
    jobs.cancel(1);
    expect(named(h.take(), "CancelExport")).toEqual([1]);
  });

  it("are forgotten while running when the server is lost, and told again", () => {
    const { h, ex, jobs } = ran("select 1");
    ex.openDialog();
    ex.start();
    const id = jobs.list[0]!.id;
    jobs.connectionLost();
    expect(jobs.list).toEqual([]);
    expect(ex.watching).toEqual([]);
    h.handle({ Jobs: [{ ...info(id), status: { Exported: done("x", 1) as never } }] });
    expect(jobs.list[0]!.state.kind).toBe("done");
  });

  it("keep fifty finished ones", () => {
    const h = setup();
    h.handle({ Jobs: Array.from({ length: 60 }, (_, i) => ({ ...info(i + 1), status: "Queued" as const })) });
    expect(useJobs().list).toHaveLength(60);
    h.handle({ ExportFinished: { job: 1, outcome: "Cancelled" } });
    expect(useJobs().list).toHaveLength(59);
  });
});

describe("storage connections", () => {
  it("add, edit, test and delete, and leave the declared ones alone", () => {
    const h = setup();
    const storage = useStorage();
    listed(h);
    storage.open();
    expect(storage.dialog?.selected).toBe("Local exports");
    storage.newForm("s3");
    const form = storage.form!;
    form.name = "Mine";
    form.settings.bucket = "b";
    form.secrets.access_key_id = "k";
    form.secrets.session_token = "";
    storage.testForm();
    storage.testForm();
    storage.submit();
    storage.submit();
    expect(names(h.sent)).toEqual(["TestStorageDraft", "SaveStorage"]);
    expect(named(h.take(), "SaveStorage")[0]).toEqual({
      original_name: null,
      name: "Mine",
      kind: "s3",
      settings: { bucket: "b" },
      secrets: { access_key_id: "k" },
    });
    h.handle({ DestinationTested: { name: "", result: { Err: "denied" } } });
    expect(storage.form!.test).toEqual({ kind: "failed", error: "denied" });
    h.handle({ StorageSaved: { Err: "name taken" } });
    expect(storage.form!.error).toBe("name taken");
    h.handle({ StorageSaved: { Ok: null } });
    expect(storage.form).toBeNull();
    expect(storage.dialog?.selected).toBe("Mine");

    // Esc leaves the form first, then the dialog.
    storage.newForm("s3");
    expect(storage.back()).toBe(true);
    expect(storage.form).toBeNull();
    expect(storage.dialog).not.toBeNull();
    expect(storage.back()).toBe(false);

    storage.edit("Local exports");
    expect(storage.form).toBeNull();
    storage.edit("Analytics archive");
    expect(storage.form).toMatchObject({ storedSecrets: true, settings: { bucket: "acme" } });
    storage.requestDelete("Local exports");
    expect(storage.deleting).toBeNull();
    // Asked first: nothing is sent until the answer is yes.
    storage.requestDelete("Analytics archive");
    expect(storage.deleting).toBe("Analytics archive");
    expect(h.take()).toEqual([]);
    storage.cancelDelete();
    storage.confirmDelete();
    expect(h.take()).toEqual([]);
    storage.requestDelete("Analytics archive");
    storage.confirmDelete();
    expect(h.take()).toEqual([{ DeleteStorage: "Analytics archive" }]);
    expect(storage.form).toBeNull();
  });

  it("test a destination once at a time", () => {
    const h = setup();
    const storage = useStorage();
    listed(h);
    storage.test("Analytics archive");
    storage.test("Analytics archive");
    storage.test("unknown");
    expect(h.take()).toEqual([{ TestDestination: "Analytics archive" }]);
    h.handle({ DestinationTested: { name: "Analytics archive", result: { Ok: null } } });
    expect(storage.tests.get("Analytics archive")).toEqual({ kind: "ok" });
  });
});

describe("scripts", () => {
  const listing = (...paths: string[]): Listing => ({
    files: paths.map((path) => ({ path, size: "1", modified: null })),
    truncated: false,
  });

  function withStorage() {
    const c = connected();
    listed(c.h);
    return { ...c, scripts: useScripts() };
  }

  it("save the editor's text, and need some", () => {
    const { h, tab, scripts } = withStorage();
    scripts.openSave();
    expect(scripts.dialog).toBeNull();
    h.w.setText(tab, "select 1");
    scripts.openSave();
    expect(scripts.dialog).toMatchObject({ mode: "save", name: "", destination: "Local exports" });
    scripts.dialog!.folder = "reports";
    scripts.dialog!.name = "daily";
    scripts.save();
    scripts.save();
    expect(h.take()).toEqual([
      { SaveScript: { destination: "Local exports", folder: "reports", name: "daily", text: "select 1" } },
    ]);
    h.handle({ ScriptSaved: { Err: "exists" } });
    expect(scripts.dialog).toMatchObject({ busy: false, error: "exists" });
    scripts.save();
    h.handle({ ScriptSaved: { Ok: "s3://x/daily.sql" } });
    expect(scripts.dialog).toBeNull();
    expect(h.server.status?.text).toContain("s3://x/daily.sql");
  });

  it("list the destination, filter, and open into a new tab without running", () => {
    const { h, scripts } = withStorage();
    scripts.openBrowser();
    expect(h.take()).toEqual([{ ListScripts: "Local exports" }]);
    h.handle({ Scripts: { destination: "Other", result: { Ok: listing("no.sql") } } });
    h.handle({ Scripts: { destination: "Local exports", result: { Ok: listing("a/One.sql", "two.sql") } } });
    scripts.dialog!.filter = "one";
    expect(scripts.files().map((f) => f.path)).toEqual(["a/One.sql"]);
    scripts.open("a/One.sql");
    scripts.open("two.sql");
    expect(named(h.take(), "OpenScript")).toHaveLength(1);
    const before = h.w.tabs.length;
    h.handle({ ScriptOpened: { destination: "Local exports", path: "a/One.sql", result: { Ok: "drop table x;\r\n" } } });
    expect(scripts.dialog).toBeNull();
    expect(h.w.tabs).toHaveLength(before + 1);
    expect(h.w.selectedTab()).toMatchObject({ title: "One.sql", text: "drop table x;\n" });
    expect(h.take().filter((c) => names([c])[0] === "Execute")).toEqual([]);
    expect(h.server.status?.text).toContain("not run");
  });

  it("ignore an answer after the dialog closed, and say why a file cannot be opened", () => {
    const { h, scripts } = withStorage();
    scripts.openBrowser();
    h.handle({ Scripts: { destination: "Local exports", result: { Ok: listing("a.sql") } } });
    scripts.open("a.sql");
    h.handle({ ScriptOpened: { destination: "Local exports", path: "a.sql", result: { Err: "too large" } } });
    expect(scripts.dialog).toMatchObject({ busy: false, error: "too large" });
    scripts.open("a.sql");
    scripts.close();
    const before = h.w.tabs.length;
    h.handle({ ScriptOpened: { destination: "Local exports", path: "a.sql", result: { Ok: "x" } } });
    expect(h.w.tabs).toHaveLength(before);
  });

  it("delete only after a confirmation", () => {
    const { h, scripts } = withStorage();
    scripts.openBrowser();
    h.handle({ Scripts: { destination: "Local exports", result: { Ok: listing("a.sql", "b.sql") } } });
    h.take();
    scripts.confirmDeletion();
    expect(scripts.back()).toBe(false);
    scripts.requestDelete("a.sql");
    // Esc takes back the question, not the dialog.
    expect(scripts.back()).toBe(true);
    expect(scripts.dialog).not.toBeNull();
    scripts.requestDelete("a.sql");
    scripts.cancelDelete();
    scripts.confirmDeletion();
    expect(h.take()).toEqual([]);
    scripts.requestDelete("a.sql");
    scripts.confirmDeletion();
    expect(h.take()).toEqual([{ DeleteScript: { destination: "Local exports", path: "a.sql" } }]);
    h.handle({ ScriptDeleted: { destination: "Local exports", path: "a.sql", result: { Ok: null } } });
    expect(scripts.files().map((f) => f.path)).toEqual(["b.sql"]);
  });
});

describe("names and sizes", () => {
  it("name files as the server does and refuse what leaves the destination", () => {
    expect(exportKey("", "", "Csv")).toBe("fathom-export.csv");
    expect(exportKey("a//./b\\c", "x.txt", "Json")).toBe("a/b/c/x.txt");
    expect(exportKey("", ".hidden", "Sql")).toBe(".hidden.sql");
    expect(exportKey("../x", "a", "Csv")).toBeNull();
    expect(exportKey("/x", "a", "Csv")).toBeNull();
    expect(exportKey("", "a/b", "Csv")).toBeNull();
    expect(tableFiles([{ schema: "a", table: "T" }, { schema: "a", table: "t" }], "Parquet")).toEqual([
      "T.parquet",
      "t_2.parquet",
    ]);
    expect(sizeLabel(999)).toBe("999 B");
    expect(sizeLabel(1_200_000)).toBe("1.2 MB");
    expect(sizeLabel(999_990)).toBe("1.0 MB");
  });
});
