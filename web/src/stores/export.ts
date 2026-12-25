// The Export dialog (`presenter/export.rs`): the rows or tables, the destination, and what may
// be run again. An export writes a new file on a storage and never overwrites.
import type { ExportFormat, ExportSource, QueryResult, Rerun } from "@protocol";
import { defineStore } from "pinia";
import { ref } from "vue";
import { exportKey, tableFiles } from "@/lib/paths";
import { dialectEngine } from "./engines";
import { useGrid } from "./grid";
import { isActive, useJobs } from "./jobs";
import { useServer } from "./server";
import { useStorage } from "./storage";
import type { Tab } from "./types";
import { useWorkspace } from "./workspace";

/** A table picked in the explorer. */
export interface TableRef {
  /** The session of the database the explorer showed it in. */
  session: number;
  schema: string;
  table: string;
}

const same = (a: TableRef, b: TableRef) =>
  a.session === b.session && a.schema === b.schema && a.table === b.table;

export const useExport = defineStore("export", () => {
  const format = ref<ExportFormat>("Csv");
  /** File name typed by the user (empty: a default name). */
  const name = ref("");
  const folder = ref("");
  const destination = ref<string | null>(null);
  const selectedOnly = ref(false);
  /** Export the rows the grid holds instead of running the statement again. */
  const onScreen = ref(false);
  /** Whether the tab's statement may be run again (set when the dialog opens). */
  const rerun = ref<Rerun>("Allowed");
  /** The user confirmed that a statement Fathom cannot understand is executed again. */
  const confirmRerun = ref(false);
  const dialogOpen = ref(false);
  /** Whole tables to export (empty: the selected tab's result). */
  const tables = ref<TableRef[]>([]);
  /** Tables picked in the explorer, to be exported together. */
  const picked = ref<TableRef[]>([]);
  /** The jobs started from the dialog, whose progress it shows until they end. */
  const watching = ref<number[]>([]);
  const error = ref<string | null>(null);

  const resultOf = (t: Tab | undefined): QueryResult | null =>
    t?.state.kind === "done" ? t.state.result : null;
  const selected = () => useWorkspace().selectedTab();

  /** Whether the selected tab shows a result that can be exported. */
  function canExport(): boolean {
    const t = selected();
    return !!resultOf(t)?.columns.length && !!t!.executed.trim();
  }

  /** Whether the statement a tab last ran may be run again. */
  function rerunOf(t: Tab | undefined): Rerun {
    if (!t) return "Allowed";
    return dialectEngine(useWorkspace().dialectOf(t.connection)).classify(t.executed).rerun;
  }

  const refused = (value: Rerun) => typeof value === "object" && "Refused" in value;

  function show(of: TableRef[]): void {
    const destinations = useStorage().destinations;
    if (!destinations.some((d) => d.name === destination.value)) {
      destination.value = destinations[0]?.name ?? null;
    }
    tables.value = of;
    watching.value = [];
    error.value = null;
    // Every export is confirmed on its own.
    confirmRerun.value = false;
    onScreen.value = false;
    selectedOnly.value = false;
    rerun.value = "Allowed";
    dialogOpen.value = true;
  }

  /** The dialog for the selected tab's result. */
  function openDialog(): void {
    if (!canExport()) {
      useServer().error("Run a query first; the export needs its result.");
      return;
    }
    show([]);
    rerun.value = rerunOf(selected());
    onScreen.value = refused(rerun.value);
  }

  function togglePicked(session: number, schema: string, table: string): void {
    const ref_ = { session, schema, table };
    const at = picked.value.findIndex((t) => same(t, ref_));
    if (at >= 0) picked.value.splice(at, 1);
    else picked.value.push(ref_);
  }

  const isPicked = (session: number, schema: string, table: string) =>
    picked.value.some((t) => same(t, { session, schema, table }));

  /** How many tables "Export..." on this table would export. */
  const tableCount = (session: number, schema: string, table: string) =>
    isPicked(session, schema, table) ? picked.value.length : 1;

  /** "Export..." on a table: that one, or all picked ones when it is one of them. */
  function exportTables(session: number, schema: string, table: string): void {
    show(isPicked(session, schema, table) ? [...picked.value] : [{ session, schema, table }]);
  }

  /** Forgets picked tables whose session is gone. */
  function forgetSessions(open: number[]): void {
    picked.value = picked.value.filter((t) => open.includes(t.session));
  }

  const files = () => tableFiles(tables.value, format.value);

  /** Closing the dialog never stops an export; see the jobs list for that. */
  function close(): void {
    dialogOpen.value = false;
    watching.value = [];
  }

  function forgetWatched(): void {
    watching.value = [];
  }

  function chooseDestination(chosen: string): void {
    if (useStorage().destinations.some((d) => d.name === chosen)) destination.value = chosen;
  }

  const rowCount = () => resultOf(selected())?.rows.length ?? 0;
  const screenTruncated = () => !!resultOf(selected())?.truncated;
  const canRerun = () => !refused(rerunOf(selected()));
  const tickedCount = () => selected()?.grid.selected.size ?? 0;

  function start_(
    session: number,
    connection: string,
    database: string | null,
    source: ExportSource,
    to: string,
    fileName: string,
    table: string | null,
    tab: number | null,
    confirmed: boolean,
  ): void {
    const jobs = useJobs();
    // What the server will call it; a bad name is refused there.
    const file = exportKey(folder.value, fileName, format.value) ?? fileName;
    const job = jobs.add("Export", connection, file, to, session);
    const sent = useServer().send({
      StartExport: {
        job,
        session,
        tab,
        confirmed,
        connection,
        database,
        source,
        destination: to,
        folder: folder.value,
        name: fileName,
        format: format.value,
        table,
      },
    });
    if (!sent) {
      jobs.drop(job);
      return;
    }
    watching.value.push(job);
    error.value = null;
  }

  function startTables(to: string): void {
    const workspace = useWorkspace();
    const of = [...tables.value];
    const named = files();
    const wasPicked = of.length === picked.value.length && of.every((t, i) => same(t, picked.value[i]!));
    of.forEach((t, i) => {
      // The connection may have been closed while the dialog was open.
      const o = workspace.openOf(t.session);
      if (!o) {
        error.value = `\`${t.table}\` is no longer connected, so it was not exported.`;
        return;
      }
      start_(
        t.session,
        o.connection,
        o.database,
        { Table: { schema: t.schema, table: t.table } },
        to,
        named[i]!,
        null,
        null,
        false,
      );
    });
    // A table that was not among the picked ones leaves the pick alone.
    if (wasPicked) picked.value = [];
  }

  function startResult(to: string): void {
    const workspace = useWorkspace();
    const server = useServer();
    const t = selected();
    if (!t) return;
    if (!canExport()) {
      server.error("Run a query first; the export needs its result.");
      return;
    }
    const result = resultOf(t)!;
    // Judged here again, whatever the dialog showed.
    const may = rerunOf(t);
    let source: ExportSource;
    if (selectedOnly.value) {
      const rows = [...t.grid.selected]
        .sort((a, b) => a - b)
        .flatMap((i) => (result.rows[i] ? [result.rows[i]] : []));
      if (!rows.length) {
        server.error("No rows are ticked.");
        return;
      }
      source = { Rows: { ...result, rows, rows_affected: null, truncated: false } };
    } else if (onScreen.value || refused(may)) {
      source = { Rows: result };
    } else {
      if (typeof may === "object" && "NeedsConfirmation" in may && !confirmRerun.value) {
        error.value = may.NeedsConfirmation;
        server.error(may.NeedsConfirmation);
        rerun.value = may;
        return;
      }
      source = { Query: t.executed };
    }
    const table = useGrid().source(t.id)?.table ?? null;
    const database = t.ranIn ?? t.database;
    const session = workspace.runnableSession(t.id);
    if (session === null) return;
    const confirmed = confirmRerun.value && typeof may === "object" && "NeedsConfirmation" in may;
    confirmRerun.value = false;
    start_(session, t.connection, database, source, to, name.value, table, t.id, confirmed);
  }

  /** Starts the export with the dialog's choices: one job, or one per table. */
  function start(): void {
    // A second click while the first is being exported does nothing.
    if (watching.value.length) return;
    const to = destination.value;
    if (to === null) {
      useServer().error("Choose a destination. Add a storage connection first.");
      return;
    }
    if (tables.value.length) startTables(to);
    else startResult(to);
  }

  function cancelWatched(): void {
    for (const id of [...watching.value]) useJobs().cancel(id);
  }

  /** Once everything the dialog started has ended: close it, or say what went wrong. */
  function watchedJobEnded(): void {
    const jobs = useJobs();
    const watched = watching.value.flatMap((id) => jobs.job(id) ?? []);
    if (!watched.length || watched.some((j) => isActive(j.state))) return;
    const failed = watched.flatMap((j) =>
      j.state.kind === "failed"
        ? [watched.length === 1 ? j.state.error : `${j.file}: ${j.state.error}`]
        : [],
    );
    const allDone = watched.every((j) => j.state.kind === "done");
    watching.value = [];
    if (allDone) {
      dialogOpen.value = false;
      // The next export is a different file; keep destination, folder and format.
      name.value = "";
    } else {
      // The dialog stays open so the name or folder can be fixed.
      error.value = failed.length ? failed.join("\n") : null;
    }
  }

  /** The list of destinations changed. */
  function onDestinations(names: string[]): void {
    if (destination.value !== null && !names.includes(destination.value)) destination.value = null;
  }

  return {
    format,
    name,
    folder,
    destination,
    selectedOnly,
    onScreen,
    rerun,
    confirmRerun,
    dialogOpen,
    tables,
    picked,
    watching,
    error,
    canExport,
    rerunOf,
    openDialog,
    togglePicked,
    isPicked,
    tableCount,
    exportTables,
    forgetSessions,
    files,
    close,
    forgetWatched,
    chooseDestination,
    rowCount,
    screenTruncated,
    canRerun,
    tickedCount,
    start,
    cancelWatched,
    watchedJobEnded,
    onDestinations,
  };
});
