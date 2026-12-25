// The jobs (exports, backups, restores): what runs on the server, its progress and how it ended
// (`presenter/export.rs` and the job parts of `backup.rs`). A job outlives the dialog, and the
// page: a new connection is told about them.
import type {
  ExportDone,
  ExportOutcome,
  JobInfo,
  JobKind,
  RestorePhase,
} from "@protocol";
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { useExport } from "./export";
import { useServer } from "./server";

/** Finished jobs kept in the list. */
const KEPT_JOBS = 50;

export interface Done {
  location: string;
  rows: number;
  bytes: number;
  truncated: boolean;
}

export type JobState =
  | { kind: "queued" }
  | { kind: "running" }
  /** Cancel was asked for; the job has not said it stopped. */
  | { kind: "cancelling" }
  | { kind: "done"; done: Done }
  | { kind: "cancelled" }
  | { kind: "failed"; error: string };

export interface Job {
  id: number;
  kind: JobKind;
  connection: string;
  /** The file being written; for a backup or restore, the database. */
  file: string;
  destination: string;
  rows: number;
  bytes: number;
  /** The size of the file being restored. */
  total: number | null;
  phase: RestorePhase | null;
  /** Warnings of a finished backup or restore, or what a cancelled restore left behind. */
  note: string | null;
  state: JobState;
  /** The session the export was started from (`null`: not one of this page's). */
  session: number | null;
  /** It runs in that session, where other statements wait until it is done. */
  holdsSession: boolean;
}

export const isActive = (state: JobState) =>
  state.kind === "queued" || state.kind === "running" || state.kind === "cancelling";

export const doneOf = (d: ExportDone): Done => ({
  location: d.location,
  rows: Number(d.rows),
  bytes: Number(d.bytes),
  truncated: d.truncated,
});

const finished = (location: string, bytes: number): JobState => ({
  kind: "done",
  done: { location, rows: 0, bytes, truncated: false },
});

const warnings = (list: string[]) => (list.length ? list.join("\n") : null);

/** Where a job of an earlier page stands. */
function stateOf(info: JobInfo): { state: JobState; note: string | null; holdsSession: boolean } {
  const status = info.status;
  const plain = (state: JobState, note: string | null = null) => ({ state, note, holdsSession: false });
  if (status === "Queued") return plain({ kind: "queued" });
  if ("Running" in status) {
    return { state: { kind: "running" }, note: null, holdsSession: status.Running.holds_session };
  }
  const outcome =
    "Exported" in status ? status.Exported : "BackedUp" in status ? status.BackedUp : status.Restored;
  if (outcome === "Cancelled") return plain({ kind: "cancelled" });
  if ("Failed" in outcome) return plain({ kind: "failed", error: outcome.Failed });
  if ("Cancelled" in outcome) return plain({ kind: "cancelled" }, outcome.Cancelled);
  if ("Exported" in status) {
    return plain({ kind: "done", done: doneOf((outcome as { Done: ExportDone }).Done) });
  }
  if ("BackedUp" in status) {
    const d = (outcome as { Done: { location: string; size: string; warnings: string[] } }).Done;
    return plain(finished(d.location, Number(d.size)), warnings(d.warnings));
  }
  const d = (outcome as { Done: { warnings: string[] } }).Done;
  return plain(finished(info.label, Number(info.bytes)), warnings(d.warnings));
}

/** Random, so that jobs of different pages do not share ids; a number holds them exactly. */
const randomId = () => crypto.getRandomValues(new Uint32Array(1))[0]! * 65_536 + 1;

export const useJobs = defineStore("jobs", () => {
  /** Oldest first. */
  const list = ref<Job[]>([]);
  /** The list of jobs is showing. */
  const open = ref(false);
  let nextJob = randomId();

  const job = (id: number) => list.value.find((j) => j.id === id);
  const active = computed(() => list.value.filter((j) => isActive(j.state)).length);

  function add(
    kind: JobKind,
    connection: string,
    file: string,
    destination: string,
    session: number | null = null,
  ): number {
    const id = nextJob++;
    list.value.push({
      id,
      kind,
      connection,
      file,
      destination,
      rows: 0,
      bytes: 0,
      total: null,
      phase: null,
      note: null,
      state: { kind: "queued" },
      session,
      holdsSession: false,
    });
    return id;
  }

  /** Forgets a job whose command never left this page. */
  function drop(id: number): void {
    list.value = list.value.filter((j) => j.id !== id);
  }

  function dropOld(): void {
    while (list.value.length > KEPT_JOBS) {
      const at = list.value.findIndex((j) => !isActive(j.state));
      if (at < 0) break;
      list.value.splice(at, 1);
    }
  }

  /** Jobs started elsewhere: by a page that has since been reloaded, or another one. */
  function onJobs(found: JobInfo[]): void {
    for (const info of found) {
      if (job(info.job)) continue;
      list.value.push({
        id: info.job,
        kind: info.kind,
        connection: info.connection,
        file: info.label,
        destination: info.destination,
        rows: Number(info.rows),
        bytes: Number(info.bytes),
        total: info.total === null ? null : Number(info.total),
        phase: info.phase,
        session: null,
        ...stateOf(info),
      });
    }
    dropOld();
  }

  /**
   * The server is gone. What was running is forgotten: a server that is still there says again
   * what runs and how it ended, and a restarted one ran nothing of it.
   */
  function connectionLost(): void {
    list.value = list.value.filter((j) => !isActive(j.state));
    useExport().forgetWatched();
  }

  function cancel(id: number): void {
    const found = job(id);
    if (!found || (found.state.kind !== "queued" && found.state.kind !== "running")) return;
    if (useServer().send({ CancelExport: id })) found.state = { kind: "cancelling" };
  }

  function clearFinished(): void {
    list.value = list.value.filter((j) => isActive(j.state));
  }

  /** Whether an export is using the session, so that a statement sent to it has to wait. */
  function sessionIsHeld(session: number): boolean {
    return list.value.some((j) => j.session === session && j.holdsSession && isActive(j.state));
  }

  function onStarted(id: number, holdsSession: boolean): void {
    const found = job(id);
    if (!found) return;
    found.holdsSession = holdsSession;
    if (found.state.kind === "queued") found.state = { kind: "running" };
    if (holdsSession) {
      useServer().info(
        `\`${found.file}\` is exported in the tab's own session: other queries of that session wait until it is done.`,
      );
    }
  }

  function onExportProgress(id: number, rows: string, bytes: string): void {
    const found = job(id);
    if (!found || !isActive(found.state)) return;
    found.rows = Number(rows);
    found.bytes = Number(bytes);
  }

  function onExportFinished(id: number, outcome: ExportOutcome): void {
    const found = job(id);
    if (!found) return;
    const server = useServer();
    if (outcome === "Cancelled") {
      found.state = { kind: "cancelled" };
      server.info(`Export of \`${found.file}\` cancelled`);
    } else if ("Failed" in outcome) {
      found.state = { kind: "failed", error: outcome.Failed };
      server.error(`Export failed: ${outcome.Failed}`);
    } else {
      const done = doneOf(outcome.Done);
      found.rows = done.rows;
      found.bytes = done.bytes;
      found.state = { kind: "done", done };
      const more = done.truncated ? " (stopped at the row limit; more rows exist)" : "";
      server.info(`Exported ${done.rows} row(s) to ${done.location}${more}`);
    }
    dropOld();
    useExport().watchedJobEnded();
  }

  function onRunning(id: number): void {
    const found = job(id);
    if (found?.state.kind === "queued") found.state = { kind: "running" };
  }

  function onProgress(id: number, phase: RestorePhase | null, bytes: string, total: string | null): void {
    const found = job(id);
    if (!found || !isActive(found.state)) return;
    found.phase = phase;
    found.bytes = Number(bytes);
    found.total = total === null ? null : Number(total);
  }

  return {
    list,
    open,
    job,
    active,
    add,
    drop,
    dropOld,
    onJobs,
    connectionLost,
    cancel,
    clearFinished,
    sessionIsHeld,
    onStarted,
    onExportProgress,
    onExportFinished,
    onRunning,
    onProgress,
  };
});
