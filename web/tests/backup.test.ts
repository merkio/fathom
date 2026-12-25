// Ported from `presenter/tests/backup.rs`.
import type { BackupOptions, Manifest, RestoreRequest } from "@protocol";
import { describe, expect, it } from "vitest";
import { canChooseTables, restoreReady, useBackup } from "@/stores/backup";
import { useJobs } from "@/stores/jobs";
import { useLayout } from "@/stores/layout";
import { usePalette } from "@/stores/palette";
import { connected, dialect, named, names, profile, setup } from "./harness";

/** Connected, with two databases and a system one, and one storage connection. */
function ready() {
  const { h, id, session } = connected(setup([dialect("postgres", "Isolated")]), {
    ...profile(),
    database: "shop",
  });
  const info = (name: string, system = false) => ({ name, accessible: true, system });
  h.handle({
    Databases: { session, result: { Ok: { current: "shop", databases: [info("app"), info("shop"), info("sys", true)] } } },
  });
  h.handle({
    Destinations: {
      items: [{ name: "Backups", kind: "s3", location: "s3://b", editable: true, settings: {} }],
      problems: [],
      kinds: ["s3"],
    },
  });
  h.take();
  return { h, id, session, backup: useBackup(), jobs: useJobs() };
}

const options = (): BackupOptions => ({
  capabilities: {
    contents: ["full", "schema_only", "data_only"],
    choose_tables: true,
    formats: [{ id: "custom", label: "Custom", file_name: "dump", gzip: false }],
    restore_owners: false,
    notes: [],
  },
  tables: [
    { schema: "public", name: "a" },
    { schema: "public", name: "b" },
  ],
});

const manifest = (database: string): Manifest => ({
  format_version: 1,
  engine: "postgres",
  server_version: "18",
  tool_version: null,
  fathom_version: "0",
  database,
  content: "full",
  tables: [],
  created_at: "2026-01-01T00:00:00Z",
  dump_format: "custom",
  data_file: "dump",
  size: "100",
  sha256: "",
  properties: {},
  warnings: [],
});

describe("backup", () => {
  it("starts one job per ticked database, once the server has answered", () => {
    const { h, id, backup, jobs } = ready();
    backup.openBackup(id);
    expect(backup.backup!.databases).toEqual([
      { name: "app", picked: false },
      { name: "shop", picked: true },
    ]);
    expect(named(h.take(), "LoadBackupOptions")).toEqual([{ connection: id, database: "shop" }]);
    backup.startBackup();
    expect(backup.backup!.error).not.toBeNull();
    h.handle({ BackupOptions: { connection: id, database: "shop", result: { Ok: options() } } });
    expect(backup.backup!.format).toBe("custom");
    backup.toggleDatabase("app");
    backup.startBackup();
    expect(named(h.take(), "StartBackup").map((c) => c.request.database)).toEqual(["app", "shop"]);
    expect(backup.backup).toBeNull();
    expect(jobs.open).toBe(true);
    expect(jobs.active).toBe(2);
    const job = jobs.list[0]!.id;
    h.handle({ JobRunning: { job } });
    h.handle({ JobProgress: { job, phase: null, bytes: "10", total: null } });
    expect(jobs.list[0]).toMatchObject({ bytes: 10, state: { kind: "running" } });
    h.handle({
      BackupFinished: { job, outcome: { Done: { path: "x", location: "/x/dump", size: "20", warnings: ["careful"] } } },
    });
    expect(jobs.list[0]).toMatchObject({ note: "careful", state: { kind: "done" } });
    jobs.cancel(jobs.list[1]!.id);
    expect(names(h.take())).toEqual(["CancelExport"]);
  });

  it("chooses tables only for one database, and needs one", () => {
    const { h, id, backup } = ready();
    backup.openBackup(id, "shop");
    h.handle({ BackupOptions: { connection: id, database: "shop", result: { Ok: options() } } });
    expect(canChooseTables(backup.backup!)).toBe(true);
    backup.backup!.chooseTables = true;
    h.take();
    backup.startBackup();
    expect(h.take()).toEqual([]);
    backup.toggleTable({ schema: "public", name: "b" });
    backup.startBackup();
    expect(named(h.take(), "StartBackup")[0]!.request.tables).toEqual([{ schema: "public", name: "b" }]);
    backup.openBackup(id, "shop");
    h.handle({ BackupOptions: { connection: id, database: "shop", result: { Ok: options() } } });
    backup.toggleDatabase("app");
    expect(canChooseTables(backup.backup!)).toBe(false);
  });
});

function restoring() {
  const c = ready();
  c.backup.openRestore(c.id);
  expect(c.h.take()).toEqual([{ ListBackups: "Backups" }]);
  c.h.handle({
    Backups: {
      destination: "Backups",
      result: { Ok: { entries: [{ path: "p", manifest: { Ok: manifest("shop") } }], truncated: false } },
    },
  });
  c.backup.selectBackup("p");
  return c;
}

function check(c: ReturnType<typeof ready>, confirm: string | null = null, refusal: string | null = null) {
  const request: RestoreRequest = named(c.h.take(), "CheckRestore")[0]!;
  c.h.handle({
    RestoreChecked: {
      request,
      result: { Ok: { manifest: manifest("shop"), confirm, refusal, warnings: [], can_restore_owners: true } },
    },
  });
}

describe("restore", () => {
  it("suggests a free name and starts only after its review", () => {
    const c = restoring();
    const dialog = () => c.backup.restore!;
    expect(dialog()).toMatchObject({ mode: "NewDatabase", database: "shop_restored" });
    c.backup.startRestore();
    expect(c.h.take()).toEqual([]);
    c.backup.review();
    check(c);
    expect(restoreReady(dialog())).toBe(true);
    c.backup.editRestore({ database: "other" });
    expect(restoreReady(dialog())).toBe(false);
    c.backup.review();
    check(c, null, "refused");
    expect(restoreReady(dialog())).toBe(false);
  });

  it("drops the answer to fields that have changed since", () => {
    const c = restoring();
    c.backup.review();
    const request = named(c.h.take(), "CheckRestore")[0]!;
    c.backup.editRestore({ database: "other" });
    c.h.handle({ RestoreChecked: { request, result: { Err: "late" } } });
    expect(c.backup.restore!.check).toBeNull();
  });

  it("overwrites only with the name typed, and reloads what the server has", () => {
    const c = restoring();
    c.backup.editRestore({ mode: "Existing", database: "shop" });
    c.backup.review();
    check(c, "shop");
    c.backup.restore!.confirmation = "Shop";
    c.backup.startRestore();
    expect(c.h.take()).toEqual([]);
    c.backup.restore!.confirmation = "shop";
    c.backup.startRestore();
    const [started] = named(c.h.take(), "StartRestore");
    expect(started!.request.confirmation).toBe("shop");
    c.backup.startRestore();
    expect(c.h.take()).toEqual([]);
    c.h.handle({ SessionsReopened: { database: "shop", sessions: [c.session] } });
    c.h.handle({
      RestoreFinished: { job: started!.job, connection: c.id, database: "shop", outcome: { Done: { warnings: [] } } },
    });
    expect(c.backup.restore).toBeNull();
    expect(c.h.server.status?.text).toContain("reconnected");
    expect(names(c.h.take())).toEqual(expect.arrayContaining(["LoadDatabases", "LoadSchema"]));
  });

  it("stays in the dialog with what was left behind after a failure", () => {
    const c = restoring();
    c.backup.review();
    check(c);
    c.backup.startRestore();
    c.h.handle({
      RestoreFinished: {
        job: c.jobs.list.at(-1)!.id,
        connection: c.id,
        database: "shop_restored",
        outcome: { Failed: "left behind" },
      },
    });
    expect(c.backup.restore!.check).toEqual({ kind: "failed", error: "left behind" });
    expect(c.h.server.status).toEqual({ kind: "error", text: "left behind" });
  });

  it("shows a database a restore made, unless everything is hidden", () => {
    const { h, id } = ready();
    const layout = useLayout();
    const restored = (database: string) => {
      h.take();
      h.handle({ RestoreFinished: { job: 99, connection: id, database, outcome: { Done: { warnings: [] } } } });
      return named(h.take(), "SaveVisibility").map((c) => c.visible);
    };
    expect(restored("copy")).toEqual([]);
    layout.visibility.set(id, ["shop"]);
    expect(restored("copy")).toEqual([["shop", "copy"]]);
    // One that was there keeps what was chosen about it.
    expect(restored("app")).toEqual([]);
    layout.visibility.set(id, []);
    expect(restored("other")).toEqual([]);
  });

  it("deletes a backup only after a confirmation", () => {
    const c = restoring();
    c.backup.confirmDeletion();
    expect(c.h.take()).toEqual([]);
    // Esc takes back the question, not the dialog.
    expect(c.backup.backRestore()).toBe(false);
    c.backup.requestDelete();
    expect(c.backup.backRestore()).toBe(true);
    expect(c.backup.restore).not.toBeNull();
    c.backup.confirmDeletion();
    expect(c.h.take()).toEqual([]);
    c.backup.requestDelete();
    c.backup.confirmDeletion();
    expect(c.h.take()).toEqual([{ DeleteBackup: { destination: "Backups", path: "p" } }]);
    c.h.handle({ BackupDeleted: { destination: "Backups", path: "p", result: { Ok: null } } });
    expect(c.h.take()).toEqual([{ ListBackups: "Backups" }]);
  });

  it("disconnects a server whose only session could not be reopened", () => {
    const c = ready();
    c.h.handle({ SessionClosed: c.session });
    expect(c.h.w.open).toEqual([]);
    expect(c.h.w.tabs).toEqual([]);
  });

  it("opens from the palette, with the history", () => {
    const c = ready();
    const palette = usePalette();
    const run = (id: string) => {
      palette.open();
      palette.accept(palette.items.find((i) => i.id === id));
    };
    run("backup");
    expect(c.backup.backup).not.toBeNull();
    run("restore");
    expect(c.backup.restore).not.toBeNull();
    c.h.take();
    run("history");
    expect(c.h.take()).toEqual(["LoadBackupHistory"]);
    c.h.handle({ BackupHistory: { Ok: [] } });
    expect(c.backup.history).toEqual({ kind: "ready", value: [] });
  });
});
