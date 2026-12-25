// Open sessions and editor tabs: running statements, the databases of a server, keeping the
// tabs, and coming back after a lost connection (`presenter/tabs.rs`, `databases.rs`,
// `saved_tabs.rs` and `events.rs`).
//
// There is one session per (connection, database), opened when first needed. A tab only ever
// runs SQL in a session whose database is the one the tab shows.
import type {
  ConnectionProfile,
  DatabaseInfo,
  DatabaseList,
  DatabaseModel,
  DialectInfo,
  HistoryEntry,
  QueryResult,
  Result,
  SavedTab,
  Schema,
  SchemaTree,
} from "@protocol";
import { defineStore } from "pinia";
import { markRaw, ref, shallowRef } from "vue";
import { useConnections } from "./connections";
import { useExport } from "./export";
import { useJobs } from "./jobs";
import { closeAllEngines, closeEngine, dialectEngine, engineOf, openEngine } from "./engines";
import { isDeclared } from "./form";
import { useSaved } from "./saved";
import { useServer } from "./server";
import { hasPending, newCompletion, newGrid, type OpenSession, type Tab } from "./types";

/** The least time between two saves of one connection's tabs. */
export const SAVE_EVERY_MS = 2000;

const LOST_WHILE_RUNNING =
  "The connection to the server was lost while this ran. It may or may not have completed; it was not run again.";

export type DatabaseState =
  | { kind: "closed" }
  | { kind: "opening" }
  | { kind: "loading" }
  | { kind: "failed"; error: string }
  | { kind: "ready" };

/** One database under an instance in the explorer. */
export interface DatabaseNode {
  name: string;
  system: boolean;
  accessible: boolean;
  state: DatabaseState;
  /** The session its tables are opened in, when ready. */
  session: number | null;
  /** It has a session of its own that may be closed. */
  closable: boolean;
  /** Isolated engines: the database's schemas. Shared ones: the database itself. */
  schemas: Schema[];
}

interface TabSync {
  /** What the server holds, as far as this side knows (`null`: unknown, write again). */
  stored: SavedTab[] | null;
  written: number | null;
}

export function schemasOf(tree: SchemaTree): Schema[] {
  return tree.catalogs.flatMap((c) => c.schemas);
}

const key = (connection: string, database: string) => `${connection}\u0000${database}`;

/** Line ends as the editor holds them. */
export const unixLines = (text: string) => text.replace(/\r\n?/g, "\n");

export const useWorkspace = defineStore("workspace", () => {
  const server = () => useServer();
  const connections = () => useConnections();

  const open = ref<OpenSession[]>([]);
  const tabs = ref<Tab[]>([]);
  const selected = ref<number | null>(null);
  const history = shallowRef<HistoryEntry[]>([]);
  const databases = ref(new Map<string, DatabaseInfo[]>());
  /** Connections asked to disconnect and not yet gone: nothing more is opened on them. */
  const closing = ref(new Set<string>());
  const opening = ref(new Set<string>());
  const openErrors = ref(new Map<string, string>());
  /** A switch waiting for the user to confirm that staged row edits may be dropped. */
  const confirmSwitch = ref<{ tab: number; database: string } | null>(null);
  /** Connections that were open when the server was lost, with their databases. */
  const resume = ref(new Map<string, Set<string>>());
  const tabSync = ref(new Map<string, TabSync>());
  /** The blank tab opened on connect, replaced by the stored ones. */
  const initialTabs = new Map<string, number>();
  let nextTab = 1;

  const tab = (id: number | null) => tabs.value.find((t) => t.id === id);
  const selectedTab = () => tab(selected.value);
  const openOf = (session: number | null) => open.value.find((o) => o.session === session);
  const sessionsOf = (connection: string) => open.value.filter((o) => o.connection === connection);
  const isOpen = (connection: string) => open.value.some((o) => o.connection === connection);

  function dialectOf(connection: string): DialectInfo {
    const session = open.value.find((o) => o.connection === connection);
    if (session) return session.dialect;
    const profile = connections().find(connection);
    return server().dialect(profile?.driver_kind ?? "ansi");
  }

  function modelOf(connection: string): DatabaseModel {
    return dialectOf(connection).databases;
  }

  /** The first session of a connection that is in `database`. */
  function sessionIn(connection: string, database: string): number | null {
    return (
      open.value.find((o) => o.connection === connection && o.database === database)?.session ?? null
    );
  }

  function isBusy(session: number): boolean {
    return tabs.value.some((t) => t.session === session && t.state.kind === "running");
  }

  function loadSchema(o: OpenSession): void {
    o.schema = { kind: "loading" };
    engineOf(o.session)?.loadSchema(null);
    server().send({ LoadSchema: o.session });
  }

  function loadDatabases(session: number): void {
    const o = openOf(session);
    if (o && server().send({ LoadDatabases: session })) o.listsInFlight += 1;
  }

  function addSession(
    session: number,
    connection: string,
    name: string,
    dialect: DialectInfo,
    database: string | null,
  ): OpenSession {
    openEngine(session, dialect);
    open.value.push({
      session,
      connection,
      name,
      dialect,
      schema: { kind: "loading" },
      database,
      listsInFlight: 0,
      usePending: false,
      temporaryTables: [],
    });
    return openOf(session)!;
  }

  function removeSessions(gone: (o: OpenSession) => boolean): void {
    for (const o of open.value.filter(gone)) closeEngine(o.session);
    open.value = open.value.filter((o) => !gone(o));
  }

  // ---- tabs ----------------------------------------------------------------------------------

  function addTab(
    connection: string,
    session: number | null,
    database: string | null,
    title: string,
  ): number {
    const id = nextTab++;
    tabs.value.push({
      id,
      connection,
      session,
      database,
      switching: null,
      ranIn: null,
      title,
      text: "",
      executed: "",
      state: { kind: "idle" },
      completion: newCompletion(),
      grid: newGrid(),
      saved: null,
      savedText: "",
    });
    return id;
  }

  /** Adds a numbered tab of the connection and selects it. */
  function pushTab(connection: string, session: number | null, database: string | null): number | null {
    const name = open.value.find((o) => o.connection === connection)?.name;
    if (name === undefined) return null;
    let number = tabs.value.filter((t) => t.connection === connection).length + 1;
    // Restored tabs keep their titles; do not repeat one of them.
    while (tabs.value.some((t) => t.title === `${name} #${number}`)) number += 1;
    const id = addTab(connection, session, database, `${name} #${number}`);
    select(id);
    return id;
  }

  function newTab(session: number): number | null {
    const o = openOf(session);
    return o ? pushTab(o.connection, session, o.database) : null;
  }

  /** A new tab where the selected one is (the "+" button), else on the first open connection. */
  function newQuery(): number | null {
    const t = selectedTab();
    if (t) {
      if (t.session !== null) return newTab(t.session);
      return t.database === null ? null : newQueryIn(t.connection, t.database);
    }
    const first = open.value[0];
    return first ? newTab(first.session) : null;
  }

  function select(id: number): void {
    if (selected.value === id || !tab(id)) return;
    selected.value = id;
    requestHistory();
    openTabDatabase(id);
  }

  function closeTab(id: number): void {
    const at = tabs.value.findIndex((t) => t.id === id);
    const t = tabs.value[at];
    if (!t) return;
    tabs.value.splice(at, 1);
    if (confirmSwitch.value?.tab === id) confirmSwitch.value = null;
    if (t.state.kind === "running" && t.session !== null) {
      server().send({ Cancel: { session: t.session, tab: id } });
    }
    if (selected.value === id) {
      selected.value = null;
      const next = tabs.value[Math.min(at, tabs.value.length - 1)];
      if (next) select(next.id);
      else history.value = [];
    }
  }

  function setText(id: number, text: string): void {
    const t = tab(id);
    if (t) t.text = text;
  }

  // ---- running -------------------------------------------------------------------------------

  /** The session a statement of this tab may run in now. Otherwise says why not. */
  function runnableSession(id: number): number | null {
    const t = tab(id);
    if (!t) return null;
    if (!server().online) {
      server().info("Not connected to the server; nothing was run.");
      return null;
    }
    if (t.switching !== null) {
      server().info(`Still opening \`${t.switching}\`; nothing was run.`);
      return null;
    }
    if (t.session === null) {
      if (!isOpen(t.connection)) {
        const name = connections().find(t.connection)?.name ?? "the database";
        server().info(`Not connected to \`${name}\`; connect first. Nothing was run.`);
        return null;
      }
      const database = t.database ?? "";
      openTabDatabase(id);
      // Attaching may have been all it took.
      const attached = tab(id)?.session ?? null;
      if (attached === null) server().info(`Opening \`${database}\`; run again when it is open.`);
      return attached;
    }
    const o = openOf(t.session);
    if (!o) return null;
    if (o.usePending) {
      if (!isBusy(o.session) && o.listsInFlight === 0) loadDatabases(o.session);
      server().info("Waiting to learn which database this session is in; nothing was run.");
      return null;
    }
    return o.session;
  }

  /** `USE` before a run on a shared engine, where tabs share a session. Whether to run. */
  function prepareUse(id: number, session: number, text: string): boolean {
    const o = openOf(session);
    if (!o) return false;
    if (o.dialect.databases !== "Shared") return true;
    const reading = engineOf(session)!.classify(text);
    if (reading.use_database !== null) {
      switchDatabase(id, reading.use_database);
      return false;
    }
    if (reading.uses_database) {
      // It would move the session under another tab's running statement.
      if (isBusy(session)) {
        server().info("Wait for the other query of this session, then run the USE.");
        return false;
      }
      o.usePending = true;
    }
    return true;
  }

  function execute(t: Tab, session: number, text: string): boolean {
    if (!server().send({ Execute: { tab: t.id, session, connection: t.connection, text } })) {
      return false;
    }
    t.state = { kind: "running" };
    return true;
  }

  function run(id: number): void {
    const t = tab(id);
    if (!t || t.state.kind === "running" || !t.text.trim()) return;
    const text = t.text;
    const session = runnableSession(id);
    if (session === null || !prepareUse(id, session, text)) return;
    if (execute(t, session, text)) {
      t.executed = text;
      t.ranIn = t.database;
      if (useJobs().sessionIsHeld(session)) {
        server().info("Waiting for the export that is using this session.");
      }
    }
  }

  function cancel(id: number): void {
    const t = tab(id);
    if (t && t.state.kind === "running" && t.session !== null) {
      server().send({ Cancel: { session: t.session, tab: id } });
    }
  }

  /** Whether running the statement the tab last ran would change nothing. */
  function isPlainRead(t: Tab): boolean {
    return dialectEngine(dialectOf(t.connection)).classify(t.executed).read_only;
  }

  /** Runs the last statement again if it is a plain read. `false`: it is not, and was not. */
  function rerunExecuted(id: number): boolean {
    const t = tab(id);
    if (!t) return true;
    if (!isPlainRead(t)) return false;
    const session = runnableSession(id);
    if (session === null || !t.executed.trim()) return true;
    execute(t, session, t.executed);
    return true;
  }

  // ---- the databases of a server --------------------------------------------------------------

  /** Opens a database of a connected server, unless it is open or on its way. */
  function openDatabase(connection: string, database: string): void {
    if (closing.value.has(connection) || !isOpen(connection) || sessionIn(connection, database) !== null) {
      return;
    }
    openErrors.value.delete(key(connection, database));
    if (opening.value.has(key(connection, database))) return;
    if (server().send({ OpenDatabase: { connection, database } })) {
      opening.value.add(key(connection, database));
    }
  }

  /** Gets a session for a tab that has none: the one in its database, or a new one. */
  function openTabDatabase(id: number): void {
    const t = tab(id);
    if (!t || t.session !== null || t.switching !== null || t.database === null) return;
    const session = sessionIn(t.connection, t.database);
    if (session !== null) {
      attach(id, session);
      return;
    }
    // A session that has not said yet which database it is in may be the one.
    const unknown = sessionsOf(t.connection).some((o) => o.database === null && o.listsInFlight > 0);
    if (!unknown) openDatabase(t.connection, t.database);
  }

  /** Puts a tab in a session. In another database, the old result and staged edits are gone. */
  function attach(id: number, session: number): void {
    const o = openOf(session);
    const t = tab(id);
    if (!o || !t) return;
    if (t.database !== o.database) {
      t.state = { kind: "idle" };
      t.executed = "";
      t.ranIn = null;
      t.grid = newGrid();
      t.completion = newCompletion();
    }
    t.session = session;
    t.database = o.database;
    t.switching = null;
  }

  /** Moves a tab to another database of its server. Asks first when row edits are staged. */
  function switchDatabase(id: number, database: string, confirmed = false): void {
    const t = tab(id);
    if (!t || modelOf(t.connection) === "Single") return;
    if (!isOpen(t.connection)) {
      // After the server was away, until the connection is open again.
      server().info("Not connected; the tab stays in its database.");
      return;
    }
    if (t.state.kind === "running" || t.grid.applying) {
      server().error("Wait for the query to finish before switching databases.");
      return;
    }
    if (t.session !== null && t.database === database) {
      // Already there: this takes back a switch still on its way.
      t.switching = null;
      server().info(`Already in \`${database}\``);
      return;
    }
    if (hasPending(t.grid) && !confirmed) {
      confirmSwitch.value = { tab: id, database };
      return;
    }
    const session = sessionIn(t.connection, database);
    if (session !== null) {
      attach(id, session);
    } else {
      t.switching = database;
      openDatabase(t.connection, database);
    }
  }

  function confirmDatabaseSwitch(): void {
    const asked = confirmSwitch.value;
    confirmSwitch.value = null;
    if (asked) switchDatabase(asked.tab, asked.database, true);
  }

  function cancelDatabaseSwitch(): void {
    confirmSwitch.value = null;
  }

  function onDatabaseOpened(connection: string, database: string, result: Result<number, string>): void {
    if (!opening.value.delete(key(connection, database))) {
      // The connection was closed meanwhile.
      if ("Ok" in result) server().send({ Disconnect: result.Ok });
      return;
    }
    if ("Err" in result) {
      for (const t of tabs.value) {
        if (t.connection === connection && t.switching === database) t.switching = null;
      }
      openErrors.value.set(key(connection, database), result.Err);
      server().error(`Could not open \`${database}\`: ${result.Err}`);
      return;
    }
    const session = result.Ok;
    const primary = open.value.find((o) => o.connection === connection);
    if (!primary) {
      server().send({ Disconnect: session });
      return;
    }
    const o = addSession(session, connection, primary.name, primary.dialect, database);
    loadSchema(o);
    loadDatabases(session);
    const waiting = tabs.value.filter(
      (t) =>
        t.connection === connection &&
        (t.switching !== null ? t.switching === database : t.session === null && t.database === database),
    );
    for (const t of waiting) attach(t.id, session);
  }

  function onDatabases(session: number, result: Result<DatabaseList, string>): void {
    const busy = isBusy(session);
    const o = openOf(session);
    if (!o) return;
    o.listsInFlight = Math.max(0, o.listsInFlight - 1);
    const connection = o.connection;
    if ("Err" in result) {
      server().error(`Could not list the databases: ${result.Err}`);
    } else {
      if (o.dialect.databases !== "Single") {
        o.database = result.Ok.current;
        // Only an answer asked for after the script finished settles it.
        if (o.listsInFlight === 0 && !busy) o.usePending = false;
        for (const t of tabs.value) if (t.session === session) t.database = o.database;
      }
      databases.value.set(connection, result.Ok.databases);
      reopen(connection);
    }
    // Restored tabs waiting to learn which database this session is in.
    const detached = tabs.value.filter(
      // A switch the user asked for decides where those go.
      (t) => t.connection === connection && t.session === null && t.switching === null,
    );
    for (const t of detached) {
      const known = t.database === null ? null : sessionIn(connection, t.database);
      if (known !== null) attach(t.id, known);
      else if (selected.value === t.id) openTabDatabase(t.id);
    }
  }

  /** The databases a tab can switch to; system and inaccessible ones only on request. */
  function databasesForTab(id: number, all: boolean): DatabaseInfo[] {
    const t = tab(id);
    if (!t || modelOf(t.connection) === "Single") return [];
    return (databases.value.get(t.connection) ?? []).filter((d) => all || (d.accessible && !d.system));
  }

  /** Whether "Set as default" makes sense for the tab. */
  function canSetDefault(id: number): boolean {
    const t = tab(id);
    if (!t || t.database === null || modelOf(t.connection) === "Single") return false;
    const profile = connections().find(t.connection);
    return !!profile && !isDeclared(profile) && profile.database !== t.database;
  }

  function setDefaultDatabase(id: number): void {
    const t = tab(id);
    if (canSetDefault(id) && t && t.database !== null) {
      server().send({ SetDefaultDatabase: { connection: t.connection, database: t.database } });
    }
  }

  function onDefaultSaved(result: Result<ConnectionProfile, string>): void {
    if ("Err" in result) {
      server().error(`Could not save the default database: ${result.Err}`);
      return;
    }
    const profile = result.Ok;
    server().info(`\`${profile.name}\` now starts in \`${profile.database ?? ""}\``);
    const store = connections();
    store.list = store.list.map((p) => (p.id === profile.id ? profile : p));
  }

  /** "New query here": a tab in the database, opening it if needed. */
  function newQueryIn(connection: string, database: string): number | null {
    const session = sessionIn(connection, database);
    return session !== null ? newTab(session) : pushTab(connection, null, database);
  }

  /** Reloads a session's schema; on a shared engine that of all the connection's sessions. */
  function refreshSchema(session: number): void {
    const target = openOf(session);
    if (!target) return;
    const shared = target.dialect.databases === "Shared";
    for (const o of open.value) {
      if (o.session === session || (shared && o.connection === target.connection)) loadSchema(o);
    }
  }

  /** Reloads everything the explorer shows of a connection. */
  function refreshConnection(connection: string): void {
    const shared = modelOf(connection) === "Shared";
    const sessions = sessionsOf(connection).map((o) => o.session);
    // One session reloads them all on a shared engine.
    for (const session of sessions.slice(0, shared ? 1 : sessions.length)) refreshSchema(session);
    const first = sessions[0];
    if (modelOf(connection) !== "Single" && first !== undefined) loadDatabases(first);
  }

  function refreshDatabase(connection: string, database: string): void {
    const shared = modelOf(connection) === "Shared";
    const session =
      sessionIn(connection, database) ?? (shared ? (sessionsOf(connection)[0]?.session ?? null) : null);
    if (session === null) {
      openDatabase(connection, database);
      return;
    }
    refreshSchema(session);
    loadDatabases(session);
  }

  function canCloseDatabase(connection: string, database: string): boolean {
    return (
      sessionIn(connection, database) !== null &&
      sessionsOf(connection).some((o) => o.database !== database)
    );
  }

  /** Closes the sessions of one database. Its tabs stay and reopen it when used. */
  function closeDatabase(connection: string, database: string): void {
    if (!canCloseDatabase(connection, database)) return;
    const sessions = sessionsOf(connection)
      .filter((o) => o.database === database)
      .map((o) => o.session);
    const inUse = tabs.value.some(
      (t) =>
        t.session !== null &&
        sessions.includes(t.session) &&
        (t.state.kind === "running" || t.grid.applying || hasPending(t.grid)),
    );
    if (inUse) {
      server().error(`A tab in \`${database}\` has a running query or staged edits; finish those first.`);
      return;
    }
    for (const t of tabs.value) {
      if (t.session !== null && sessions.includes(t.session)) {
        t.session = null;
        t.grid = newGrid();
      }
    }
    removeSessions((o) => sessions.includes(o.session));
    for (const session of sessions) server().send({ Disconnect: session });
  }

  function databaseNode(
    connection: string,
    mode: DatabaseModel,
    info: DatabaseInfo,
  ): DatabaseNode {
    const sessions = sessionsOf(connection);
    const own = sessions.find((o) => o.database === info.name);
    const node: DatabaseNode = {
      name: info.name,
      system: info.system,
      accessible: info.accessible,
      state: { kind: "closed" },
      session: own?.session ?? null,
      closable: canCloseDatabase(connection, info.name),
      schemas: [],
    };
    const pending = () => {
      const error = openErrors.value.get(key(connection, info.name));
      if (opening.value.has(key(connection, info.name))) node.state = { kind: "opening" };
      else if (error !== undefined) node.state = { kind: "failed", error };
    };
    if (mode === "Isolated") {
      if (!own) pending();
      else if (own.schema.kind === "loading") node.state = { kind: "loading" };
      else if (own.schema.kind === "failed") node.state = { kind: "failed", error: own.schema.error };
      else {
        node.state = { kind: "ready" };
        node.schemas = schemasOf(own.schema.value);
      }
      return node;
    }
    // Shared: any session reads every user database. Prefer the selected tab's.
    const current = selectedTab()?.session ?? null;
    const rank = (o: OpenSession) =>
      (o.database === info.name ? 0 : 2) + (o.session === current ? 0 : 1);
    const ordered = [...sessions].sort((a, b) => rank(a) - rank(b));
    for (const o of ordered) {
      if (o.schema.kind !== "ready") continue;
      const schema = schemasOf(o.schema.value).find((s) => s.name === info.name);
      if (schema) {
        node.state = { kind: "ready" };
        node.session = o.session;
        node.schemas = [schema];
        return node;
      }
    }
    // Not in any tree: empty, or a system database that only its own session reads.
    const readers = ordered.filter((o) => !info.system || o.database === info.name);
    const ready = readers.find((o) => o.schema.kind === "ready");
    const failed = readers.map((o) => o.schema).find((s) => s.kind === "failed");
    if (ready) {
      node.state = { kind: "ready" };
      node.session = ready.session;
    } else if (readers.some((o) => o.schema.kind === "loading")) {
      node.state = { kind: "loading" };
    } else if (failed) {
      node.state = { kind: "failed", error: failed.error };
    } else {
      pending();
    }
    return node;
  }

  // ---- connecting and closing -----------------------------------------------------------------

  function onConnected(connection: string, session: number): void {
    const profile = connections().find(connection);
    const name = profile?.name ?? "connection";
    const dialect = server().dialect(profile?.driver_kind ?? "ansi");
    const database =
      dialect.databases !== "Single" && profile?.database ? profile.database : null;
    const o = addSession(session, connection, name, dialect, database);
    loadSchema(o);
    const resuming = resume.value.has(connection);
    if (resuming) {
      // The tabs are still here: put back those that belong to this session.
      for (const t of tabs.value) {
        if (t.connection !== connection || t.session !== null) continue;
        if (dialect.databases === "Single" || (database !== null && t.database === database)) {
          attach(t.id, session);
        }
      }
    } else {
      const id = newTab(session);
      if (id !== null) initialTabs.set(connection, id);
    }
    server().send({ LoadVisibility: connection });
    loadDatabases(session);
    if (resuming && dialect.databases === "Single") resume.value.delete(connection);
    // Also when the server was lost before the stored tabs had arrived.
    if (!tabSync.value.has(connection)) {
      const mine = tabs.value.filter((t) => t.connection === connection);
      if (resuming && mine.length === 1 && !mine[0]!.text.trim()) initialTabs.set(connection, mine[0]!.id);
      server().send({ LoadTabs: connection });
    }
    // A new tab asks for its history itself.
    if (resuming) requestHistory();
    server().info(`Connected to \`${name}\``);
  }

  /** After reconnecting: opens the databases that were open, without running anything. */
  function reopen(connection: string): void {
    const wanted = resume.value.get(connection);
    if (!wanted) return;
    resume.value.delete(connection);
    for (const database of wanted) openDatabase(connection, database);
  }

  /** Disconnects the connection a session belongs to: all its sessions. */
  function disconnect(session: number): void {
    const connection = openOf(session)?.connection;
    if (connection === undefined) return;
    // Whatever changed since the last save, then never again for this opening.
    flushTabsOf(connection);
    closing.value.add(connection);
    for (const k of [...opening.value]) if (k.startsWith(`${connection}\u0000`)) opening.value.delete(k);
    for (const o of sessionsOf(connection)) server().send({ Disconnect: o.session });
  }

  function forgetConnection(connection: string): void {
    closing.value.delete(connection);
    tabSync.value.delete(connection);
    resume.value.delete(connection);
    initialTabs.delete(connection);
    databases.value.delete(connection);
    for (const set of [opening.value, openErrors.value]) {
      for (const k of [...set.keys()]) if (k.startsWith(`${connection}\u0000`)) set.delete(k);
    }
    removeSessions((o) => o.connection === connection);
    useExport().forgetSessions(open.value.map((o) => o.session));
    for (const t of tabs.value.filter((t) => t.connection === connection)) {
      // The session is already gone; skip the cancel that `closeTab` would send.
      t.state = { kind: "idle" };
      closeTab(t.id);
    }
  }

  function onDisconnected(session: number): void {
    // A session closed on its own (one database) is already gone from `open`.
    const connection = openOf(session)?.connection;
    if (connection !== undefined) forgetConnection(connection);
  }

  /** Tabs waiting for a reconnect whose connection no longer exists. */
  function dropForgottenTabs(list: ConnectionProfile[]): void {
    for (const connection of [...resume.value.keys()]) {
      if (!list.some((p) => p.id === connection) && !isOpen(connection)) forgetConnection(connection);
    }
  }

  /** A session the server closed and could not open again. */
  function onSessionClosed(session: number): void {
    const o = openOf(session);
    if (!o) return;
    if (sessionsOf(o.connection).length === 1) {
      onDisconnected(session);
      return;
    }
    for (const t of tabs.value) if (t.session === session) t.session = null;
    removeSessions((x) => x.session === session);
  }

  /** The server is gone, and with it every session. Tabs, results and staged edits stay. */
  function connectionLost(): void {
    for (const connection of new Set(open.value.map((o) => o.connection))) {
      const wanted = new Set(resume.value.get(connection));
      for (const o of sessionsOf(connection)) if (o.database !== null) wanted.add(o.database);
      resume.value.set(connection, wanted);
    }
    closing.value.clear();
    opening.value.clear();
    openErrors.value.clear();
    databases.value.clear();
    initialTabs.clear();
    open.value = [];
    closeAllEngines();
    useExport().forgetSessions([]);
    for (const t of tabs.value) {
      t.session = null;
      t.switching = null;
      if (t.state.kind === "running") t.state = { kind: "failed", error: LOST_WHILE_RUNNING };
      if (t.grid.applying) {
        t.grid.applying = false;
        server().error(
          "The connection was lost while changes were being applied. Refresh to see whether they were.",
        );
      }
    }
    // What the server has stored is no longer certain.
    for (const sync of tabSync.value.values()) sync.stored = null;
  }

  /** Reconnects what was open. Nothing is run. */
  function connectionBack(): void {
    for (const connection of resume.value.keys()) connections().connect(connection);
  }

  // ---- what ran -------------------------------------------------------------------------------

  function onQueryFinished(id: number, result: Result<QueryResult, string>): void {
    const t = tab(id);
    if (!t) return;
    const session = t.session;
    const executed = t.executed;
    const succeeded = "Ok" in result;
    t.state =
      "Ok" in result
        ? { kind: "done", result: markRaw(result.Ok) }
        : { kind: "failed", error: result.Err };
    // A new result: whatever was staged for the old one no longer applies.
    t.grid = newGrid();
    const o = openOf(session);
    if (o && executed) {
      const reading = engineOf(o.session)!.classify(executed);
      if (succeeded) {
        for (const name of reading.temporary_tables) {
          if (!o.temporaryTables.includes(name)) o.temporaryTables.push(name);
        }
      }
      if (succeeded && (reading.changes_schema || reading.changes_search_path)) {
        refreshSchema(o.session);
      }
      // Also after a failure: the statements before it did run.
      if (o.dialect.databases !== "Single" && reading.changes_databases) loadDatabases(o.session);
    }
    if (selectedTab()?.connection === t.connection) requestHistory();
  }

  function onSchema(session: number, result: Result<SchemaTree, string>): void {
    const o = openOf(session);
    if (!o) return;
    if ("Err" in result) {
      o.schema = { kind: "failed", error: result.Err };
      return;
    }
    engineOf(session)!.loadSchema(result.Ok);
    o.schema = { kind: "ready", value: markRaw(result.Ok) };
  }

  function requestHistory(): void {
    const connection = selectedTab()?.connection;
    if (connection !== undefined) server().send({ LoadHistory: connection });
  }

  function onHistory(connection: string, result: Result<HistoryEntry[], string>): void {
    if (selectedTab()?.connection !== connection) return;
    if ("Err" in result) {
      server().error(`Could not load history: ${result.Err}`);
      return;
    }
    const texts = result.Ok.map((e) => e.text);
    for (const o of sessionsOf(connection)) engineOf(o.session)?.setRecent(texts);
    history.value = result.Ok;
  }

  /** Puts a history entry's SQL into the selected tab. */
  function useHistory(index: number): void {
    const entry = history.value[index];
    const t = selectedTab();
    if (entry && t) t.text = unixLines(entry.text);
  }

  /** Opens a tab holding `SELECT * FROM <table> LIMIT 100`. It is not executed. */
  function openTable(session: number, schema: string, table: string): void {
    const engine = engineOf(session);
    if (!engine) return;
    const text = `SELECT * FROM ${engine.quoteIdentifier(schema)}.${engine.quoteIdentifier(table)} LIMIT 100;`;
    // An empty editor of the same instance is filled in; otherwise a new tab is opened.
    const current = selectedTab();
    const reuse = current && current.session === session && !current.text.trim() && current.saved === null;
    const t = tab(reuse ? current.id : newTab(session));
    if (t) t.text = text;
  }

  // ---- keeping the tabs -----------------------------------------------------------------------
  // Tabs are saved only after the stored ones were loaded, so a slow or failed load never
  // overwrites them, and never because a connection closed.

  function tabsToKeep(connection: string): SavedTab[] {
    return tabs.value
      .filter((t) => t.connection === connection && t.text.trim())
      .map((t) => ({ title: t.title, text: t.text, database: t.database, saved: t.saved }));
  }

  function differs(connection: string, stored: SavedTab[] | null): boolean {
    const kept = tabsToKeep(connection);
    return (
      stored === null ||
      stored.length !== kept.length ||
      kept.some((t, i) => {
        const s = stored[i]!;
        return t.title !== s.title || t.text !== s.text || t.database !== s.database || t.saved !== s.saved;
      })
    );
  }

  function writeTabs(connection: string, now: number): void {
    const sync = tabSync.value.get(connection);
    const list = tabsToKeep(connection);
    if (sync && server().send({ SaveTabs: { connection, tabs: list } })) {
      sync.stored = list;
      sync.written = now;
    }
  }

  /** How long until a change to the tabs is due to be saved (`null`: nothing changed). */
  function tabsSaveIn(now: number): number | null {
    let soonest: number | null = null;
    for (const [connection, sync] of tabSync.value) {
      // Not while it waits to be connected again.
      if (!isOpen(connection) || !differs(connection, sync.stored)) continue;
      const wait = sync.written === null ? 0 : Math.max(0, SAVE_EVERY_MS - (now - sync.written));
      soonest = soonest === null ? wait : Math.min(soonest, wait);
    }
    return soonest;
  }

  function saveChangedTabs(now: number): void {
    for (const [connection, sync] of tabSync.value) {
      const due = sync.written === null || now - sync.written >= SAVE_EVERY_MS;
      if (due && isOpen(connection) && differs(connection, sync.stored)) writeTabs(connection, now);
    }
  }

  /** Saves every change now, for a page that is about to go away. */
  function flushAllTabs(): void {
    for (const [connection, sync] of tabSync.value) {
      if (isOpen(connection) && differs(connection, sync.stored)) writeTabs(connection, Date.now());
    }
  }

  function flushTabsOf(connection: string): void {
    const sync = tabSync.value.get(connection);
    if (sync && differs(connection, sync.stored)) writeTabs(connection, Date.now());
    tabSync.value.delete(connection);
  }

  function onTabs(connection: string, result: Result<SavedTab[], string>): void {
    const primary = open.value.find((o) => o.connection === connection);
    if (!primary || tabSync.value.has(connection)) return;
    if ("Err" in result) {
      server().error(`Could not load the tabs: ${result.Err}`);
      return;
    }
    const stored = result.Ok;
    tabSync.value.set(connection, { stored, written: null });
    const initial = initialTabs.get(connection);
    initialTabs.delete(connection);
    if (!stored.length) return;
    const single = modelOf(connection) === "Single";
    let first: number | null = null;
    for (const entry of stored) {
      const named = single ? null : entry.database;
      // Without a database it belongs to the connection's first session; with one, it is
      // attached now if that is open, else when it is selected or run.
      const session = named === null ? primary.session : sessionIn(connection, named);
      const database = named ?? primary.database;
      const linked = useSaved().list.find((q) => q.id === entry.saved);
      const id = addTab(connection, session, database, entry.title);
      const t = tab(id)!;
      t.text = unixLines(entry.text);
      if (linked) {
        t.saved = linked.id;
        t.savedText = unixLines(linked.text);
      }
      first ??= id;
    }
    // The blank tab opened on connect makes way, unless it was used meanwhile.
    const blank = tab(initial ?? null);
    if (blank && !blank.text.trim() && blank.saved === null && blank.state.kind === "idle") {
      const wasSelected = selected.value === blank.id;
      tabs.value = tabs.value.filter((t) => t.id !== blank.id);
      if (wasSelected) {
        selected.value = null;
        if (first !== null) select(first);
      }
    }
  }

  return {
    open,
    tabs,
    selected,
    history,
    databases,
    closing,
    opening,
    openErrors,
    confirmSwitch,
    resume,
    tabSync,
    tab,
    selectedTab,
    openOf,
    sessionsOf,
    isOpen,
    dialectOf,
    modelOf,
    sessionIn,
    isBusy,
    newTab,
    newQuery,
    select,
    closeTab,
    setText,
    runnableSession,
    run,
    cancel,
    isPlainRead,
    rerunExecuted,
    openDatabase,
    openTabDatabase,
    switchDatabase,
    confirmDatabaseSwitch,
    cancelDatabaseSwitch,
    onDatabaseOpened,
    onDatabases,
    databasesForTab,
    canSetDefault,
    setDefaultDatabase,
    onDefaultSaved,
    newQueryIn,
    refreshSchema,
    refreshConnection,
    refreshDatabase,
    canCloseDatabase,
    closeDatabase,
    databaseNode,
    loadDatabases,
    onConnected,
    disconnect,
    onDisconnected,
    dropForgottenTabs,
    onSessionClosed,
    connectionLost,
    connectionBack,
    onQueryFinished,
    onSchema,
    requestHistory,
    onHistory,
    useHistory,
    openTable,
    tabsSaveIn,
    saveChangedTabs,
    flushAllTabs,
    onTabs,
  };
});
