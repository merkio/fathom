// Backing up and restoring (`presenter/backup.rs`): the two dialogs, the history, and what a
// restore changes. A restore is reviewed first, and only then, with the database's name typed
// where it is about to be overwritten, can it be started. The server checks all of it again.
import type {
  BackupContent,
  BackupList,
  BackupOptions,
  BackupOutcome,
  BackupRecord,
  RestoreCheck,
  RestoreMode,
  RestoreOutcome,
  RestoreRequest,
  Result,
  TableName,
} from "@protocol";
import { defineStore } from "pinia";
import { ref } from "vue";
import { useConnections } from "./connections";
import { useJobs } from "./jobs";
import { useLayout } from "./layout";
import { useServer } from "./server";
import { useStorage } from "./storage";
import type { Load } from "./types";
import { useWorkspace } from "./workspace";

export interface BackupDialog {
  connection: string;
  /** The databases that can be backed up, and whether each is ticked. */
  databases: { name: string; picked: boolean }[];
  options: Load<BackupOptions>;
  /** The database the options (and so the tables) were asked for. */
  optionsFor: string;
  content: BackupContent;
  format: string;
  chooseTables: boolean;
  tables: TableName[];
  destination: string | null;
  folder: string;
  error: string | null;
}

export interface RestoreDialog {
  destination: string | null;
  list: Load<BackupList>;
  /** The chosen backup's folder. */
  selected: string | null;
  connection: string | null;
  mode: RestoreMode;
  database: string;
  /** What the user typed to allow overwriting. */
  confirmation: string;
  owners: boolean;
  /** What the last review found; `null` until one is asked for. */
  check: Load<RestoreCheck> | null;
  confirmDelete: boolean;
  /** The restore started from the dialog. */
  job: number | null;
}

export const CONTENT_LABELS: Record<BackupContent, string> = {
  full: "Schema and data",
  schema_only: "Schema only",
  data_only: "Data only",
};

const sameTable = (a: TableName, b: TableName) => a.schema === b.schema && a.name === b.name;

export const pickedDatabases = (d: BackupDialog) => d.databases.filter((x) => x.picked).map((x) => x.name);

/** Tables can be chosen: the engine allows it and one database is ticked. */
export function canChooseTables(d: BackupDialog): boolean {
  const picked = pickedDatabases(d);
  return (
    d.options.kind === "ready" &&
    d.options.value.capabilities.choose_tables &&
    picked.length === 1 &&
    picked[0] === d.optionsFor
  );
}

/** The request as the dialog's fields say it, when they say enough. */
function requestOf(d: RestoreDialog): RestoreRequest | null {
  if (!d.database.trim() || d.destination === null || d.selected === null || d.connection === null) {
    return null;
  }
  return {
    destination: d.destination,
    path: d.selected,
    connection: d.connection,
    database: d.database,
    mode: d.mode,
    confirmation: null,
    owners: d.owners,
  };
}

/** The reviewed restore may be started: nothing refuses it, and what has to be typed is. */
export function restoreReady(d: RestoreDialog): boolean {
  if (d.check?.kind !== "ready" || d.job !== null) return false;
  const { refusal, confirm } = d.check.value;
  return refusal === null && (confirm === null || confirm === d.confirmation);
}

export const useBackup = defineStore("backup", () => {
  const backup = ref<BackupDialog | null>(null);
  const restore = ref<RestoreDialog | null>(null);
  /** The backups made through this server, when showing. */
  const history = ref<Load<BackupRecord[]> | null>(null);
  /** What to add to the message of the restore that is ending. */
  let reconnected: string | null = null;

  const workspace = () => useWorkspace();
  const connections = () => useConnections();

  const currentConnection = () =>
    workspace().selectedTab()?.connection ?? workspace().open[0]?.connection ?? null;

  /** The databases of a connection that the backup dialog offers. */
  function candidates(connection: string): string[] {
    const single = workspace().modelOf(connection) === "Single";
    const listed = single ? undefined : workspace().databases.get(connection);
    if (listed) {
      const all = useLayout().prefs.all_databases;
      return listed.filter((d) => d.accessible && (!d.system || all)).map((d) => d.name);
    }
    const database = connections().find(connection)?.database;
    return database ? [database] : [];
  }

  function databaseOfSelected(connection: string): string | null {
    const t = workspace().selectedTab();
    return (
      (t?.connection === connection ? t.database : null) ??
      connections().find(connection)?.database ??
      null
    );
  }

  /** Opens the backup dialog for a server, with `database` (else the current one) ticked. */
  function openBackup(connection: string | null = null, database: string | null = null): void {
    const of = connection ?? currentConnection();
    if (of === null) {
      useServer().error("Connect to a server first.");
      return;
    }
    const wanted = database ?? databaseOfSelected(of);
    const names = candidates(of);
    if (database !== null && !names.includes(database)) names.push(database);
    if (!names.length) {
      useServer().error("The databases of this server are not known yet; connect to it first.");
      return;
    }
    const pick = wanted !== null && names.includes(wanted) ? wanted : names.length === 1 ? names[0] : null;
    backup.value = {
      connection: of,
      databases: names.map((name) => ({ name, picked: name === pick })),
      options: { kind: "loading" },
      optionsFor: "",
      content: "full",
      format: "",
      chooseTables: false,
      tables: [],
      destination: useStorage().destinations[0]?.name ?? null,
      folder: "",
      error: null,
    };
    loadOptions();
  }

  /** Asks what the engine supports (and the tables), for the first ticked database. */
  function loadOptions(): void {
    const d = backup.value;
    if (!d) return;
    const picked = pickedDatabases(d);
    const database = picked[0] ?? d.databases[0]?.name ?? "";
    // What the engine supports holds for the whole server; only the tables depend on the
    // database, and they are offered for one.
    if (database === d.optionsFor || (picked.length !== 1 && d.optionsFor)) return;
    d.optionsFor = database;
    d.tables = [];
    d.options = { kind: "loading" };
    useServer().send({ LoadBackupOptions: { connection: d.connection, database } });
  }

  function toggleDatabase(name: string): void {
    const d = backup.value;
    const entry = d?.databases.find((x) => x.name === name);
    if (!d || !entry) return;
    entry.picked = !entry.picked;
    if (pickedDatabases(d).length !== 1) d.chooseTables = false;
    loadOptions();
  }

  function toggleTable(table: TableName): void {
    const d = backup.value;
    if (!d) return;
    const at = d.tables.findIndex((t) => sameTable(t, table));
    if (at >= 0) d.tables.splice(at, 1);
    else d.tables.push(table);
  }

  const hasTable = (table: TableName) => !!backup.value?.tables.some((t) => sameTable(t, table));

  function closeBackup(): void {
    backup.value = null;
  }

  function onBackupOptions(connection: string, database: string, result: Result<BackupOptions, string>): void {
    const d = backup.value;
    if (!d || d.connection !== connection || d.optionsFor !== database) return;
    if ("Err" in result) {
      d.options = { kind: "failed", error: result.Err };
      return;
    }
    const { capabilities } = result.Ok;
    if (!capabilities.contents.includes(d.content)) d.content = "full";
    if (!capabilities.formats.some((f) => f.id === d.format)) d.format = capabilities.formats[0]?.id ?? "";
    d.options = { kind: "ready", value: result.Ok };
  }

  /** Starts one backup per ticked database and closes the dialog; the jobs list shows them. */
  function startBackup(): void {
    const d = backup.value;
    if (!d) return;
    const databases = pickedDatabases(d);
    const tables =
      d.chooseTables && canChooseTables(d)
        ? [...d.tables].sort((a, b) =>
            a.schema === b.schema ? a.name.localeCompare(b.name) : a.schema.localeCompare(b.schema),
          )
        : [];
    const problem = !databases.length
      ? "Tick at least one database."
      : d.destination === null
        ? "Choose a storage connection."
        : d.options.kind !== "ready"
          ? "Wait until the database has answered."
          : d.chooseTables && !tables.length
            ? "Tick at least one table, or back up the whole database."
            : null;
    if (problem !== null || d.destination === null) {
      d.error = problem;
      return;
    }
    const jobs = useJobs();
    for (const database of databases) {
      const job = jobs.add("Backup", d.connection, database, d.destination);
      const sent = useServer().send({
        StartBackup: {
          job,
          request: {
            connection: d.connection,
            database,
            destination: d.destination,
            folder: d.folder,
            content: d.content,
            tables,
            format: d.format,
          },
        },
      });
      if (!sent) {
        jobs.drop(job);
        return;
      }
    }
    backup.value = null;
    jobs.open = true;
  }

  function onBackupFinished(id: number, outcome: BackupOutcome): void {
    const jobs = useJobs();
    const job = jobs.job(id);
    if (!job) return;
    const database = job.file;
    const server = useServer();
    if (outcome === "Cancelled") {
      job.state = { kind: "cancelled" };
      server.info(`Backup of \`${database}\` cancelled`);
    } else if ("Failed" in outcome) {
      job.state = { kind: "failed", error: outcome.Failed };
      server.error(`Backup of \`${database}\` failed: ${outcome.Failed}`);
    } else {
      const { location, size, warnings } = outcome.Done;
      job.bytes = Number(size);
      job.note = warnings.length ? warnings.join("\n") : null;
      job.state = { kind: "done", done: { location, rows: 0, bytes: Number(size), truncated: false } };
      const more = warnings.length ? " (with warnings, see the jobs list)" : "";
      server.info(`Backed up \`${database}\` to ${location}${more}`);
    }
    jobs.dropOld();
    // The list and the history, where they are showing, are out of date.
    refreshBackups();
    if (history.value) server.send("LoadBackupHistory");
  }

  // ---- restore --------------------------------------------------------------------------------

  /** Opens the restore dialog; with a database, to restore into that one. */
  function openRestore(connection: string | null = null, database: string | null = null): void {
    restore.value = {
      destination: useStorage().destinations[0]?.name ?? null,
      list: { kind: "loading" },
      selected: null,
      connection: connection ?? currentConnection() ?? connections().list[0]?.id ?? null,
      mode: database === null ? "NewDatabase" : "Existing",
      database: database ?? "",
      confirmation: "",
      owners: false,
      check: null,
      confirmDelete: false,
      job: null,
    };
    refreshBackups();
  }

  function closeRestore(): void {
    restore.value = null;
  }

  /** Reads the list of backups again. */
  function refreshBackups(): void {
    const d = restore.value;
    if (!d) return;
    if (d.destination === null) {
      d.list = { kind: "failed", error: "Add a storage connection first." };
      return;
    }
    d.list = { kind: "loading" };
    useServer().send({ ListBackups: d.destination });
  }

  function chooseStorage(name: string): void {
    const d = restore.value;
    if (!d || d.destination === name) return;
    d.destination = name;
    d.selected = null;
    d.check = null;
    refreshBackups();
  }

  /** A name for a new database that the server does not have yet. */
  function freeName(connection: string, wanted: string): string {
    const listed = workspace().databases.get(connection) ?? [];
    const taken = (name: string) => listed.some((d) => d.name === name);
    if (!taken(wanted)) return wanted;
    let name = `${wanted}_restored`;
    for (let n = 2; taken(name); n++) name = `${wanted}_restored_${n}`;
    return name;
  }

  function selectBackup(path: string): void {
    const d = restore.value;
    if (!d || d.list.kind !== "ready") return;
    const manifest = d.list.value.entries.find((e) => e.path === path)?.manifest;
    const database = manifest && "Ok" in manifest ? manifest.Ok.database : null;
    d.selected = path;
    // A SQLite database is a file: the backup only knows its name, not where to put it.
    if (
      database !== null &&
      d.connection !== null &&
      d.mode === "NewDatabase" &&
      workspace().modelOf(d.connection) !== "Single"
    ) {
      d.database = freeName(d.connection, database);
    }
    d.confirmation = "";
    d.check = null;
    d.confirmDelete = false;
  }

  /** Changes one of the dialog's choices; what was reviewed no longer counts. */
  function editRestore(change: Partial<Pick<RestoreDialog, "connection" | "mode" | "database">>): void {
    const d = restore.value;
    if (!d) return;
    Object.assign(d, change);
    d.check = null;
    d.confirmation = "";
  }

  /** Asks what the restore would meet. Changes nothing. */
  function review(): void {
    const d = restore.value;
    if (!d) return;
    const request = requestOf(d);
    if (!request) {
      d.check = { kind: "failed", error: "Choose a backup, a connection and a database name." };
      return;
    }
    d.confirmation = "";
    if (useServer().send({ CheckRestore: request })) d.check = { kind: "loading" };
  }

  function onRestoreChecked(request: RestoreRequest, result: Result<RestoreCheck, string>): void {
    const d = restore.value;
    const now = d && requestOf(d);
    // An answer to fields that have changed since is dropped.
    const same =
      now &&
      (["destination", "path", "connection", "database", "mode", "owners"] as const).every(
        (k) => now[k] === request[k],
      );
    if (!d || !same || d.check === null) return;
    d.check = "Ok" in result ? { kind: "ready", value: result.Ok } : { kind: "failed", error: result.Err };
  }

  /** The user's explicit action after the review. */
  function startRestore(): void {
    const d = restore.value;
    if (!d || !restoreReady(d)) return;
    const request = requestOf(d);
    if (!request) return;
    if (d.check?.kind === "ready" && d.check.value.confirm !== null) request.confirmation = d.confirmation;
    const jobs = useJobs();
    const job = jobs.add("Restore", request.connection, request.database, request.destination);
    if (useServer().send({ StartRestore: { job, request } })) d.job = job;
    else jobs.drop(job);
  }

  function onRestoreFinished(id: number, connection: string, database: string, outcome: RestoreOutcome): void {
    const jobs = useJobs();
    const job = jobs.job(id);
    const server = useServer();
    const note = reconnected;
    reconnected = null;
    const done = "Done" in outcome;
    let failed: string | null = null;
    if ("Done" in outcome) {
      useLayout().showNewDatabase(connection, database);
      if (job) {
        const bytes = job.total ?? job.bytes;
        job.bytes = bytes;
        job.note = outcome.Done.warnings.length ? outcome.Done.warnings.join("\n") : null;
        job.state = { kind: "done", done: { location: database, rows: 0, bytes, truncated: false } };
      }
      server.info(`Restored into \`${database}\`${note ? `. ${note}` : ""}`);
    } else {
      const message = "Cancelled" in outcome ? outcome.Cancelled : outcome.Failed;
      if (job) {
        job.state = "Cancelled" in outcome ? { kind: "cancelled" } : { kind: "failed", error: message };
        job.note = "Cancelled" in outcome ? message : null;
      }
      if ("Failed" in outcome) failed = message;
      server.error(note ? `${message}\n${note}` : message);
    }
    jobs.dropOld();
    const d = restore.value;
    if (d && d.job === id) {
      d.job = null;
      d.confirmation = "";
      d.check = failed === null ? null : { kind: "failed", error: failed };
      if (done) restore.value = null;
    }
    afterRestore(connection, database);
  }

  /** The server changed, whether the restore worked or not. */
  function afterRestore(connection: string, database: string): void {
    const w = workspace();
    const shared = w.modelOf(connection) !== "Isolated";
    const sessions = w.sessionsOf(connection);
    if (sessions[0]) w.loadDatabases(sessions[0].session);
    for (const o of sessions.filter((o) => shared || o.database === database)) {
      w.refreshSchema(o.session);
    }
  }

  /** Sent just before the restore's end, whose message then says it too. */
  function onSessionsReopened(database: string, sessions: number[]): void {
    for (const session of sessions) workspace().refreshSchema(session);
    reconnected = `Sessions on \`${database}\` were reconnected: temporary tables and open transactions in them are gone.`;
  }

  // ---- deleting and history ---------------------------------------------------------------------

  function requestDelete(): void {
    if (restore.value?.selected) restore.value.confirmDelete = true;
  }

  function cancelDelete(): void {
    if (restore.value) restore.value.confirmDelete = false;
  }

  /** Esc inside the restore dialog: takes back the question, if one is asked. */
  function backRestore(): boolean {
    if (!restore.value?.confirmDelete) return false;
    cancelDelete();
    return true;
  }

  function confirmDeletion(): void {
    const d = restore.value;
    if (!d?.confirmDelete) return;
    d.confirmDelete = false;
    if (d.destination !== null && d.selected !== null) {
      useServer().send({ DeleteBackup: { destination: d.destination, path: d.selected } });
    }
  }

  function onBackups(destination: string, result: Result<BackupList, string>): void {
    const d = restore.value;
    if (d?.destination !== destination) return;
    if ("Err" in result) {
      d.list = { kind: "failed", error: result.Err };
      return;
    }
    if (!result.Ok.entries.some((e) => e.path === d.selected)) {
      d.selected = null;
      d.check = null;
    }
    d.list = { kind: "ready", value: result.Ok };
  }

  function onBackupDeleted(result: Result<null, string>): void {
    const server = useServer();
    if ("Ok" in result) server.info("Backup deleted");
    else server.error(`Could not delete: ${result.Err}`);
    refreshBackups();
    if (history.value) server.send("LoadBackupHistory");
  }

  function openHistory(): void {
    history.value = { kind: "loading" };
    useServer().send("LoadBackupHistory");
  }

  function closeHistory(): void {
    history.value = null;
  }

  function onHistory(result: Result<BackupRecord[], string>): void {
    if (!history.value) return;
    history.value =
      "Ok" in result ? { kind: "ready", value: result.Ok } : { kind: "failed", error: result.Err };
  }

  /** The server is gone: what was asked for will not be answered. */
  function connectionLost(): void {
    const lost = { kind: "failed", error: "The connection to the server was lost." } as const;
    reconnected = null;
    if (backup.value?.options.kind === "loading") {
      backup.value.options = lost;
      backup.value.optionsFor = "";
    }
    const d = restore.value;
    if (d) {
      if (d.list.kind === "loading") d.list = lost;
      if (d.check?.kind === "loading") d.check = lost;
      d.job = null;
    }
    if (history.value?.kind === "loading") history.value = lost;
  }

  return {
    backup,
    restore,
    history,
    openBackup,
    toggleDatabase,
    toggleTable,
    hasTable,
    closeBackup,
    onBackupOptions,
    startBackup,
    onBackupFinished,
    openRestore,
    closeRestore,
    refreshBackups,
    chooseStorage,
    selectBackup,
    editRestore,
    review,
    onRestoreChecked,
    startRestore,
    onRestoreFinished,
    onSessionsReopened,
    requestDelete,
    cancelDelete,
    backRestore,
    confirmDeletion,
    onBackups,
    onBackupDeleted,
    openHistory,
    closeHistory,
    onHistory,
    connectionLost,
  };
});
