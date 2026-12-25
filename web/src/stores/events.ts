// How each event from the server changes the state (`presenter/events.rs`), and the start and
// loss of a connection.
import type { Event, Welcome } from "@protocol";
import { dispatch } from "@/protocol/frames";
import type { LinkState } from "@/protocol/link";
import { useAi } from "./ai";
import { useBackup } from "./backup";
import { useConnections } from "./connections";
import { useInline } from "./inline";
import { useJobs } from "./jobs";
import { useScripts } from "./scripts";
import { useStorage } from "./storage";
import { useGrid } from "./grid";
import { useLayout } from "./layout";
import { useSaved } from "./saved";
import { useServer } from "./server";
import { useWorkspace } from "./workspace";

export function handle(event: Event): void {
  const server = useServer();
  const workspace = useWorkspace();
  const connections = useConnections();
  const layout = useLayout();
  const saved = useSaved();
  // Any event may change what completion knows (schema, database, history, ...).
  server.generation += 1;
  dispatch(event, {
    Connections: (r) => connections.onConnections(r),
    ConnectionProblems: (p) => connections.onProblems(p),
    Saved: (r) => connections.onSaved(r),
    Deleted: (r) => {
      if ("Ok" in r) server.send("LoadConnections");
      else server.error(`Could not delete: ${r.Err}`);
    },
    TestFinished: (r) => {
      connections.testing = false;
      // The message already says what failed.
      if ("Ok" in r) server.info("Connection successful");
      else server.error(r.Err);
    },
    Connected: (e) => connections.onConnected(e.connection, e.result),
    DatabaseOpened: (e) => workspace.onDatabaseOpened(e.connection, e.database, e.result),
    Disconnected: (session) => workspace.onDisconnected(session),
    Databases: (e) => {
      const connection = workspace.openOf(e.session)?.connection;
      const first = connection !== undefined && !workspace.databases.has(connection);
      workspace.onDatabases(e.session, e.result);
      if (connection !== undefined && "Ok" in e.result) {
        if (first) layout.tickUnlisted(connection);
        layout.retickInstances(connection);
      }
    },
    DefaultDatabaseSaved: (r) => workspace.onDefaultSaved(r),
    Tabs: (e) => workspace.onTabs(e.connection, e.result),
    Schema: (e) => {
      const o = workspace.openOf(e.session);
      // A single database's dialog lists the schemas of the tree.
      const single = o?.dialect.databases === "Single" && o.schema.kind === "loading";
      workspace.onSchema(e.session, e.result);
      if (single && "Ok" in e.result) layout.tickUnlisted(o.connection);
    },
    QueryFinished: (e) => workspace.onQueryFinished(e.tab, e.result),
    History: (e) => workspace.onHistory(e.connection, e.result),
    ChangesApplied: (e) => useGrid().onApplied(e.tab, e.result),
    Visibility: (e) => layout.onVisibility(e.connection, e.result),
    UiPrefs: (r) => layout.onPrefs(r),
    SavedQueries: (r) => saved.onSavedQueries(r),
    QuerySaved: (e) => saved.onQuerySaved(e.tab, e.result),
    Notice: (r) => {
      if ("Ok" in r) server.info(r.Ok);
      else server.error(r.Err);
    },
    SessionClosed: (session) => workspace.onSessionClosed(session),
    SessionsReopened: (e) => useBackup().onSessionsReopened(e.database, e.sessions),
    Jobs: (list) => useJobs().onJobs(list),
    ExportStarted: (e) => useJobs().onStarted(e.job, e.holds_session),
    ExportProgress: (e) => useJobs().onExportProgress(e.job, e.rows, e.bytes),
    ExportFinished: (e) => useJobs().onExportFinished(e.job, e.outcome),
    JobRunning: (e) => useJobs().onRunning(e.job),
    JobProgress: (e) => useJobs().onProgress(e.job, e.phase, e.bytes, e.total),
    BackupOptions: (e) => useBackup().onBackupOptions(e.connection, e.database, e.result),
    BackupFinished: (e) => useBackup().onBackupFinished(e.job, e.outcome),
    RestoreFinished: (e) => useBackup().onRestoreFinished(e.job, e.connection, e.database, e.outcome),
    Backups: (e) => useBackup().onBackups(e.destination, e.result),
    RestoreChecked: (e) => useBackup().onRestoreChecked(e.request, e.result),
    BackupDeleted: (e) => useBackup().onBackupDeleted(e.result),
    BackupHistory: (r) => useBackup().onHistory(r),
    ScriptSaved: (r) => useScripts().onSaved(r),
    Scripts: (e) => useScripts().onScripts(e.destination, e.result),
    ScriptOpened: (e) => useScripts().onOpened(e.destination, e.path, e.result),
    ScriptDeleted: (e) => useScripts().onDeleted(e.destination, e.path, e.result),
    Destinations: (e) => useStorage().onDestinations(e.items, e.problems, e.kinds),
    StorageSaved: (r) => useStorage().onSaved(r),
    DestinationTested: (e) => useStorage().onTested(e.name, e.result),
    AiText: (e) => useAi().onText(e.id, e.text),
    AiFinished: (e) => useAi().onFinished(e.id, e.result),
    AiPreview: (p) => useAi().onPreview(p),
    AiSettings: (r) => useAi().onSettings(r),
    ApiKeyStatus: (e) => useAi().onKeyStatus(e.provider, e.set),
    Models: (e) => useAi().onModels(e.provider, e.result),
    InlineText: (e) => useInline().onText(e.id, e.completion),
    InlineDone: (e) => useInline().onDone(e.id, e.error),
    InlineSettings: (r) => useInline().onSettings(r),
  });
}

/** What every new connection asks for first. */
function loadEverything(): void {
  const server = useServer();
  server.send("LoadConnections");
  server.send("LoadUiPrefs");
  server.send("LoadSavedQueries");
  server.send("LoadDestinations");
  server.send("LoadAiSettings");
  server.send("LoadInlineSettings");
  for (const [provider, needsKey] of server.welcome?.llm_providers ?? []) {
    if (needsKey) server.send({ LoadApiKeyStatus: provider });
  }
}

function ready(welcome: Welcome): void {
  useServer().welcome = welcome;
  useAi().setProviders(welcome.llm_providers);
  loadEverything();
  useWorkspace().connectionBack();
}

export function onLinkState(state: LinkState): void {
  const server = useServer();
  const wasReady = server.link.kind === "ready";
  server.link = state;
  if (wasReady && state.kind !== "ready") {
    const connections = useConnections();
    connections.connecting.clear();
    connections.testing = false;
    useWorkspace().connectionLost();
    useJobs().connectionLost();
    useStorage().connectionLost();
    useScripts().connectionLost();
    useBackup().connectionLost();
    useAi().connectionLost();
    useInline().connectionLost();
  }
  if (state.kind === "ready") ready(state.welcome);
}
