// Generated from the Rust types of the wire protocol. Do not edit:
// FATHOM_UPDATE=1 cargo test -p protocol
//
// Numbers: a 64-bit integer that is data (a cell, a count, a size) is an `Int64` string of
// digits; use `BigInt` for arithmetic. Identifiers, positions and time parts are numbers.
// Secrets (passwords, keys, the token) only ever travel from the front end.
//
// Offsets: in messages to and from the server they count UTF-8 bytes (`InlineSuggest.cursor`,
// the range of an inline suggestion). To and from the `sql-wasm` module (`CompletionRequest`,
// `Completion`, `SignatureHelp`, `Diagnostic`, `HighlightSpan`) they count UTF-16 code units,
// whatever the comments on those types say.

/** A 64-bit integer as a string of decimal digits. */
export type Int64 = string;
/** A float; JSON has no NaN or infinity, so those are strings. */
export type Float = number | "NaN" | "Infinity" | "-Infinity";
/** Bytes as standard, padded base64. */
export type Base64 = string;
export type Result<T, E> = { Ok: T } | { Err: E };
/** A half-open range of offsets. */
export type Range = { start: number; end: number };
export type Duration = { secs: number; nanos: number };
/** An instant, counted from 1970-01-01T00:00:00Z. */
export type SystemTime = { secs_since_epoch: number; nanos_since_epoch: number };

export const PROTOCOL_VERSION = 8;

/** What the front end sends. */
export type ClientFrame =
  /** First frame of a connection. */
  | { Hello: {
    version: number;
    token: string;
  } }
  | { Command: Command };

/** What the backend sends. */
export type ServerFrame =
  /** Answer to an accepted `Hello`. */
  | { Welcome: Welcome }
  /** The connection is refused (wrong version or token); the server then closes it. */
  | { Rejected: {
    reason: string;
  } }
  | { Event: Event }
  /**
   * A piece of a frame too large to send in one go. Join the `part`s up to the one marked
   * `last` and decode that as a frame. Only one frame is in pieces at a time; other whole
   * frames (progress, streaming text) may arrive in between.
   */
  | { Chunk: {
    part: string;
    last: boolean;
  } };

export type CompletionRequest = {
  sql: string;
  /** Byte offset of the cursor. */
  cursor: number;
  options: Options;
};

export type Completion = {
  suggestions: Suggestion[];
  /** The schema is not loaded, so tables and columns are missing. */
  schema_loading: boolean;
};

/** The call the cursor is in. */
export type SignatureHelp = {
  /** For example `substring(string, [start]) -> text`. */
  label: string;
  /** Byte ranges of the parameters within `label`. */
  params: Range[];
  /** The parameter the cursor is at. */
  active: number | null;
};

/** A name that does not exist, or that could mean several things. */
export type Diagnostic = {
  /** Byte range of the name. */
  range: Range;
  kind: DiagnosticKind;
  message: string;
  /** Names that exist and are close to it. */
  suggestions: string[];
};

/** A coloured piece of the text. Whitespace has none. */
export type HighlightSpan = {
  range: Range;
  class: HighlightClass;
};

export type SqlClassification = {
  /**
   * The database, when the text is exactly one `USE name`: switch the tab instead of
   * running it (on engines where a session sees every database).
   */
  use_database: string | null;
  /** Some statement starts with `USE`. */
  uses_database: boolean;
  /** The list of databases, or the session's one, may change. */
  changes_databases: boolean;
  /** Loaded schema metadata is out of date afterwards. */
  changes_schema: boolean;
  changes_search_path: boolean;
  /** Judged from the text alone and conservatively. */
  effect: SessionEffectKind;
  /**
   * Every statement is a plain read by the guard that read-only connections and query
   * exports use, so running the text again changes nothing.
   */
  read_only: boolean;
  /** Whether an export may run the text again. */
  rerun: Rerun;
  /** Temporary tables the text makes (introspection does not list them). */
  temporary_tables: string[];
};

/** The one table a query reads, when the rows of its result can be edited. */
export type EditableTable = {
  schema: string;
  table: string;
  primary_key: string[];
};

/** UI to backend. `Debug` is safe: `SecretString` redacts itself. */
export type Command =
  | "LoadConnections"
  | { SaveConnection: {
    profile: ConnectionProfile;
    password: string | null;
  } }
  | { DeleteConnection: ConnectionId }
  | { TestConnection: {
    profile: ConnectionProfile;
    password: string | null;
  } }
  | { Connect: ConnectionId }
  /** Opens another session of a connection, in the named database. */
  | { OpenDatabase: {
    connection: ConnectionId;
    database: string;
  } }
  | { Disconnect: SessionId }
  | { LoadSchema: SessionId }
  /** Lists the databases of the session's server. */
  | { LoadDatabases: SessionId }
  /** Makes `database` the one the connection starts in. */
  | { SetDefaultDatabase: {
    connection: ConnectionId;
    database: string;
  } }
  /** The editor tabs a connection had when it was last open. */
  | { LoadTabs: ConnectionId }
  | { SaveTabs: {
    connection: ConnectionId;
    tabs: SavedTab[];
  } }
  | { Execute: {
    tab: TabId;
    session: SessionId;
    connection: ConnectionId;
    text: string;
  } }
  /**
   * Cancels the tab's statement, whether it runs or still waits for the session. Nothing
   * else running in the session is stopped.
   */
  | { Cancel: {
    session: SessionId;
    tab: TabId;
  } }
  | { LoadHistory: ConnectionId }
  /** Starts an AI request; the reply streams back as `AiText` events. */
  | { AiAsk: AiAsk }
  /** Stops a running AI request; the partial reply is delivered as `AiFinished`. */
  | { AiStop: AiId }
  /** Builds the exact prompt a request would send, without sending anything. */
  | { AiPreview: AiAsk }
  | "LoadAiSettings"
  | { SaveAiSettings: AiSettings }
  | { SaveApiKey: {
    provider: ProviderId;
    key: string;
  } }
  | { ClearApiKey: ProviderId }
  | { LoadApiKeyStatus: ProviderId }
  | { ListModels: ProviderId }
  /**
   * Asks for an inline completion at `cursor` (byte offset) of `text`. The use case refuses,
   * without contacting any provider, unless inline suggestions are enabled.
   */
  | { InlineSuggest: {
    id: AiId;
    session: SessionId;
    text: string;
    cursor: number;
  } }
  /** Cancels a pending or running inline request (it became stale). */
  | { InlineCancel: AiId }
  | "LoadInlineSettings"
  | { SaveInlineSettings: InlineSettings }
  | "LoadUiPrefs"
  | { SaveUiPrefs: UiPrefs }
  /** Which databases of an instance the explorer shows. */
  | { LoadVisibility: ConnectionId }
  /** Applies the user's reviewed row edits (never sent without their explicit action). */
  | { ApplyChanges: {
    tab: TabId;
    session: SessionId;
    changes: TableChanges;
  } }
  | { SaveVisibility: {
    connection: ConnectionId;
    visible: string[];
  } }
  /**
   * Writes data to a new file in a configured destination, as a job of its own: it reports
   * with `ExportStarted`, `ExportProgress` and `ExportFinished`. Existing files are never
   * overwritten. Closing the connection cancels it.
   */
  | { StartExport: {
    job: JobId;
    /**
     * The session of the tab (or of the explorer's database). The export uses a session
     * of its own, unless this one may hold state a new one lacks; then it runs in this one
     * and other work on it waits.
     */
    session: SessionId;
    /** The tab whose result is exported (`None` for a whole table). */
    tab: TabId | null;
    /** The user confirmed that a statement Fathom cannot understand is executed again. */
    confirmed: boolean;
    connection: ConnectionId;
    /** The database of the server the data is in (`None`: the connection's default). */
    database: string | null;
    source: ExportSource;
    /** The configured destination's name. */
    destination: string;
    /** Folder inside the destination (may be empty). */
    folder: string;
    /** File name (empty: a default; a missing extension is added). */
    name: string;
    format: ExportFormat;
    /** The table the rows came from, for the SQL format. */
    table: string | null;
  } }
  /** Cancels a job of any kind. */
  | { CancelExport: JobId }
  /** The running and recently finished jobs. */
  | "LoadJobs"
  /** What can be backed up of one database, for the dialog. */
  | { LoadBackupOptions: {
    connection: ConnectionId;
    database: string;
  } }
  /** Backs up one database, as a job: `JobRunning`, `JobProgress`, `BackupFinished`. */
  | { StartBackup: {
    job: JobId;
    request: BackupRequest;
  } }
  /** The backups in a storage connection, found by their manifests. */
  | { ListBackups: string }
  /** What a restore would meet. Changes nothing. */
  | { CheckRestore: RestoreRequest }
  /**
   * Restores a backup, as a job: `JobRunning`, `JobProgress`, `RestoreFinished`. Only sent
   * by the user's explicit action.
   */
  | { StartRestore: {
    job: JobId;
    request: RestoreRequest;
  } }
  /** Deletes a backup (only sent after the user confirmed it). */
  | { DeleteBackup: {
    destination: string;
    path: string;
  } }
  | "LoadBackupHistory"
  /** Saves the text as a new `.sql` file in a destination. */
  | { SaveScript: {
    destination: string;
    folder: string;
    name: string;
    text: string;
  } }
  /** Lists the `.sql` files of a destination. */
  | { ListScripts: string }
  /** Reads a script. It is never run. */
  | { OpenScript: {
    destination: string;
    path: string;
  } }
  /** Deletes a script (only sent after the user confirmed it). */
  | { DeleteScript: {
    destination: string;
    path: string;
  } }
  /** Lists the configured export destinations. */
  | "LoadDestinations"
  | "LoadSavedQueries"
  /** Saves a query under a name (`id`: update that one; `None`: a new one). */
  | { SaveQuery: {
    tab: TabId;
    draft: SaveDraft;
  } }
  | { DeleteSavedQuery: SavedQueryId }
  /** Checks that a destination can be written to. */
  | { TestDestination: string }
  /** Saves a storage connection from the form (new or edited), then re-sends the list. */
  | { SaveStorage: ConnectionDraft }
  | { DeleteStorage: string }
  /** Tests the form's values without saving. */
  | { TestStorageDraft: ConnectionDraft };

/** What a front end needs to construct its presenter. */
export type Welcome = {
  version: number;
  dialects: DialectInfo[];
  /** Each LLM provider, and whether it needs an API key. */
  llm_providers: ([ProviderId, boolean])[];
  /** What the server allows, so that a front end offers only what works. */
  host: HostInfo;
  /** The keyboard shortcuts of the server's `fathom.toml`. */
  keys: ServerKeys;
};

/** Backend to UI. */
export type Event =
  /**
   * Jobs the front end may not know of: sent to a new connection, to others when one starts
   * a job, and as the answer to `LoadJobs`.
   */
  | { Jobs: JobInfo[] }
  /** What was wrong with connections declared in `fathom.toml`. */
  | { ConnectionProblems: string[] }
  | { Connections: Result<ConnectionProfile[], string> }
  | { Saved: Result<ConnectionProfile, string> }
  | { Deleted: Result<ConnectionId, string> }
  | { TestFinished: Result<null, string> }
  | { Connected: {
    connection: ConnectionId;
    result: Result<SessionId, string>;
  } }
  | { DatabaseOpened: {
    connection: ConnectionId;
    database: string;
    result: Result<SessionId, string>;
  } }
  | { Disconnected: SessionId }
  | { Databases: {
    session: SessionId;
    result: Result<DatabaseList, string>;
  } }
  /** The connection with its new default database. */
  | { DefaultDatabaseSaved: Result<ConnectionProfile, string> }
  | { Tabs: {
    connection: ConnectionId;
    result: Result<SavedTab[], string>;
  } }
  | { Schema: {
    session: SessionId;
    result: Result<SchemaTree, string>;
  } }
  | { QueryFinished: {
    tab: TabId;
    result: Result<QueryResult, string>;
  } }
  | { History: {
    connection: ConnectionId;
    result: Result<HistoryEntry[], string>;
  } }
  /** A piece of a streaming AI reply. */
  | { AiText: {
    id: AiId;
    text: string;
  } }
  /** The AI request ended: the parsed reply, or an error (text already streamed stays). */
  | { AiFinished: {
    id: AiId;
    result: Result<AssistReply, string>;
  } }
  | { AiPreview: PromptPreview }
  | { AiSettings: Result<AiSettings, string> }
  /** Whether a key is stored for the provider (`None`: it needs none). */
  | { ApiKeyStatus: {
    provider: ProviderId;
    set: boolean | null;
  } }
  | { Models: {
    provider: ProviderId;
    result: Result<ModelInfo[], string>;
  } }
  /** Plain confirmation or failure of a settings action. */
  | { Notice: Result<string, string> }
  /** The inline completion as it grows. */
  | { InlineText: {
    id: AiId;
    completion: InlineCompletion;
  } }
  /** The inline request ended. `error` is `None` for success and for "suggestions are off". */
  | { InlineDone: {
    id: AiId;
    error: string | null;
  } }
  | { InlineSettings: Result<InlineSettings, string> }
  | { UiPrefs: Result<UiPrefs, string> }
  | { ChangesApplied: {
    tab: TabId;
    result: Result<ApplyOutcome, string>;
  } }
  /** `None`: the user has not chosen yet (everything is shown). */
  | { Visibility: {
    connection: ConnectionId;
    result: Result<string[] | null, string>;
  } }
  | { SavedQueries: Result<SavedQuery[], string> }
  | { QuerySaved: {
    tab: TabId;
    result: Result<SavedQuery, string>;
  } }
  | { Destinations: {
    items: DestinationInfo[];
    problems: string[];
    /** The adapter kinds the user may add. */
    kinds: string[];
  } }
  /** Result of saving a storage connection from the form. */
  | { StorageSaved: Result<null, string> }
  | { DestinationTested: {
    name: string;
    result: Result<null, string>;
  } }
  /** The export left the queue and is running. */
  | { ExportStarted: {
    job: JobId;
    /** It runs in the tab's session: other statements there wait until it is done. */
    holds_session: boolean;
  } }
  | { ExportProgress: {
    job: JobId;
    rows: Int64;
    bytes: Int64;
  } }
  | { ExportFinished: {
    job: JobId;
    outcome: ExportOutcome;
  } }
  | { BackupOptions: {
    connection: ConnectionId;
    database: string;
    result: Result<BackupOptions, string>;
  } }
  /** A backup or restore left the queue and is running. */
  | { JobRunning: {
    job: JobId;
  } }
  | { JobProgress: {
    job: JobId;
    /** For a restore: whether it still checks the file or restores it. */
    phase: RestorePhase | null;
    bytes: Int64;
    /** The size of the data file, when it is known. */
    total: Int64 | null;
  } }
  | { BackupFinished: {
    job: JobId;
    outcome: BackupOutcome;
  } }
  | { RestoreFinished: {
    job: JobId;
    connection: ConnectionId;
    database: string;
    outcome: RestoreOutcome;
  } }
  /** Sessions on an overwritten database were closed and opened again. */
  | { SessionsReopened: {
    database: string;
    sessions: SessionId[];
  } }
  /** A session closed for a restore could not be opened again. */
  | { SessionClosed: SessionId }
  | { Backups: {
    destination: string;
    result: Result<BackupList, string>;
  } }
  | { RestoreChecked: {
    request: RestoreRequest;
    /** Boxed: it carries a whole manifest, far more than other events. */
    result: Result<RestoreCheck, string>;
  } }
  | { BackupDeleted: {
    destination: string;
    path: string;
    result: Result<null, string>;
  } }
  | { BackupHistory: Result<BackupRecord[], string> }
  /** Where the saved script is. */
  | { ScriptSaved: Result<string, string> }
  | { Scripts: {
    destination: string;
    result: Result<Listing, string>;
  } }
  | { ScriptOpened: {
    destination: string;
    path: string;
    result: Result<string, string>;
  } }
  | { ScriptDeleted: {
    destination: string;
    path: string;
    result: Result<null, string>;
  } };

export type Options = {
  /** Add an alias to table suggestions after `FROM` and `JOIN`. */
  table_aliases: boolean;
  /** Offer snippets at the start of a statement. */
  snippets: boolean;
  /**
   * The database the session is in, where that decides what an unqualified name means
   * (engines on which one session sees every database). Overrides the schema's search path.
   */
  database: string | null;
  /**
   * Tables that exist in the session although the schema does not list them (temporary
   * tables). Diagnostics never report them.
   */
  known_tables: string[];
};

/** One completion. Editors replace `range` with `text`; both completion sources share this type. */
export type Suggestion = {
  /** Byte range of the input to replace. */
  range: Range;
  text: string;
  kind: SuggestionKind;
  source: SuggestionSource;
  /** Extra information for display, such as a column's type or its table. */
  detail: string | null;
  /** What to show instead of `text` (snippets). */
  label: string | null;
  /** Byte ranges of the label (or text) that matched what was typed. */
  matches: Range[];
  /** Longer description: key, default, referenced table, signature. */
  doc: string | null;
  /** Byte ranges within `text` for the editor to step through with Tab, in order. */
  placeholders: Range[];
  /** The typed word is this suggestion's whole name. */
  exact: boolean;
};

export type DiagnosticKind =
  | "UnknownTable"
  | "UnknownColumn"
  | "UnknownAlias"
  | "AmbiguousColumn";

export type HighlightClass =
  | "Keyword"
  | "Function"
  | "Identifier"
  | "String"
  | "Number"
  | "Comment"
  | "Punctuation";

/** What running a statement can leave behind in its session. */
export type SessionEffectKind =
  /** A plain read. */
  | "Nothing"
  /** Changes data. */
  | "Writes"
  /** May change how later statements see the database. */
  | "Settings";

/** Whether an export may run a statement again. */
export type Rerun =
  /** A plain read. */
  | "Allowed"
  /** It does more than read: never. The text says why and what to do instead. */
  | { Refused: string }
  /** It could not be understood: only after the user confirmed that it is executed again. */
  | { NeedsConfirmation: string };

export type ConnectionProfile = {
  id: ConnectionId;
  name: string;
  driver_kind: DriverKind;
  host: string;
  port: number | null;
  database: string | null;
  username: string;
  /** Where the password lives. There is intentionally no password field. */
  secret_ref: SecretRef | null;
  /** Driver-specific options (TLS mode, timeouts, ...). */
  options: Record<string, string>;
};

export type ConnectionId = string;

/** An open database session, as known to the UI. */
export type SessionId = number;

export type SavedTab = {
  title: string;
  text: string;
  /** The database of the server the tab was in. */
  database: string | null;
  /** The saved query it shows. */
  saved: SavedQueryId | null;
};

/** An editor tab. */
export type TabId = number;

/**
 * Everything a request needs. The schema is metadata only; `sample_rows` is `Some` only when
 * the user opted in for this single request.
 */
export type AiAsk = {
  id: AiId;
  provider: ProviderId;
  model: ModelId;
  /** The kind of database the query is for; the backend resolves its dialect. */
  driver: DriverKind;
  schema: SchemaTree;
  task: AiTask;
  sample_rows: QueryResult | null;
};

/** One AI request, from the click on "Ask" to its finished reply. */
export type AiId = number;

/** The user's current choice. */
export type AiSettings = {
  provider: ProviderId | null;
  model: ModelId | null;
};

export type ProviderId = string;

/** The user's inline-suggestion settings. `Default` is off. */
export type InlineSettings = {
  enabled: boolean;
  /** A small, fast model is recommended (a local Ollama model). */
  provider: ProviderId | null;
  model: ModelId | null;
};

/**
 * The saved layout and appearance. `Default` shows the explorer and the results panel; the
 * History/AI side panel is opt-in.
 */
export type UiPrefs = {
  theme: ThemePreference;
  explorer: boolean;
  results: boolean;
  side_panel: boolean;
  /** List system databases and ones the user may not open. */
  all_databases: boolean;
  /** Completion adds an alias to a table suggested after `FROM` or `JOIN`. */
  table_aliases: boolean;
  /** Names that do not exist are underlined in the editor. */
  diagnostics: boolean;
};

/** Changes for one table, applied together. */
export type TableChanges = {
  schema: string | null;
  table: string;
  /**
   * Declared type of each column as introspection reported it. Databases that need an
   * explicit conversion for typed columns use it; others ignore it.
   */
  column_types: ([string, string])[];
  changes: RowChange[];
};

/** One job (an export, a backup or a restore), chosen by the front end that starts it. */
export type JobId = number;

/** Which rows an export holds. */
export type ExportSource =
  /** Run this statement again, without the grid's row limit (may hold more than the grid). */
  | { Query: string }
  /** Every row of a table or view. */
  | { Table: {
    schema: string;
    table: string;
  } }
  /** Exactly these rows, already on screen (the user's selection). */
  | { Rows: QueryResult };

export type ExportFormat =
  | "Csv"
  | "Json"
  /** `INSERT` statements, one per row (for loading the data elsewhere; never run by Fathom). */
  | "Sql"
  /** Apache Parquet (binary; column types are inferred from the values). */
  | "Parquet";

export type BackupRequest = {
  connection: ConnectionId;
  database: string;
  /** The storage connection's name. */
  destination: string;
  /** A folder inside it (may be empty). */
  folder: string;
  content: BackupContent;
  /** Empty: the whole database. */
  tables: TableName[];
  /** A [`DumpFormat::id`]; empty: the engine's default. */
  format: string;
};

export type RestoreRequest = {
  destination: string;
  /** The backup's folder. */
  path: string;
  connection: ConnectionId;
  database: string;
  mode: RestoreMode;
  /** What the user typed to allow overwriting a database that holds something. */
  confirmation: string | null;
  /** Also restore owners and privileges. */
  owners: boolean;
};

/** What the user typed when saving. */
export type SaveDraft = {
  /** `Some` to update an existing saved query (rename or new text), `None` for a new one. */
  id: SavedQueryId | null;
  name: string;
  text: string;
  connection: ConnectionId | null;
};

export type SavedQueryId = string;

/** What the form submits. */
export type ConnectionDraft = {
  /** The name the connection had before this edit (`None` for a new one). */
  original_name: string | null;
  name: string;
  kind: string;
  settings: Record<string, string>;
  /** Secrets typed in the form. An empty value on an edit keeps the stored one. */
  secrets: Record<string, string>;
};

/** A database dialect with owned data, so it can cross the wire. */
export type DialectInfo = {
  kind: DriverKind;
  name: string;
  identifier_quote: string;
  quote_mixed_case: boolean;
  limit_style: LimitStyle;
  databases: DatabaseModel;
  keywords: string[];
  functions: FunctionInfo[];
};

/** What a front end has to know about the machine to offer only what works there. */
export type HostInfo = {
  /**
   * A server that front ends reach over the network: no SQLite connections, no options
   * that name files, socket paths or AWS profiles from a front end.
   */
  hosted: boolean;
  /** Typed passwords and keys are still there after a restart. */
  secrets_persist: boolean;
  /** The storage kinds a front end may add, each with its form. */
  storage_kinds: StorageKindForm[];
};

/** What a front end applies over its own default shortcuts. */
export type ServerKeys = {
  overrides: KeyOverride[];
  /** What was wrong with `[keys]`. */
  problems: string[];
};

/**
 * One job as the backend knows it. On a server jobs outlive the page that started them, so a
 * new connection is told about them.
 */
export type JobInfo = {
  job: JobId;
  kind: JobKind;
  connection: ConnectionId;
  /** The database it works on, when known. */
  database: string | null;
  destination: string;
  /** The file of an export, the database of a backup or restore. */
  label: string;
  status: JobStatus;
  /** Progress so far. */
  rows: Int64;
  bytes: Int64;
  total: Int64 | null;
  phase: RestorePhase | null;
};

/** The databases of a server and the one the session is in. */
export type DatabaseList = {
  current: string | null;
  databases: DatabaseInfo[];
};

export type SchemaTree = {
  catalogs: Catalog[];
  /**
   * The schemas an unqualified name is looked up in, in order (PostgreSQL's search path, the
   * session's database elsewhere). Empty when the adapter does not know.
   */
  search_path: string[];
};

export type QueryResult = {
  columns: ResultColumn[];
  rows: Value[][];
  rows_affected: Int64 | null;
  elapsed: Duration;
  truncated: boolean;
};

export type HistoryEntry = {
  connection_id: ConnectionId;
  text: string;
  executed_at: SystemTime;
  elapsed: Duration;
  succeeded: boolean;
};

/** A finished reply, parsed and classified. */
export type AssistReply = {
  text: string;
  sql: string | null;
  explanation: string;
  /** Classification of `sql`; drives the read/write/DDL badge. */
  safety: SafetyReport | null;
  warning: string | null;
  usage: Usage | null;
};

/** Exactly what a request will send, for the privacy preview. */
export type PromptPreview = {
  provider: ProviderId;
  model: ModelId;
  template: string;
  system: string;
  messages: ChatMessage[];
  includes_sample_rows: boolean;
  schema_tables_sent: Int64;
  schema_tables_total: Int64;
};

export type ModelInfo = {
  id: ModelId;
  display_name: string;
};

/** A suggestion with the safety label of the statement it would complete. */
export type InlineCompletion = {
  suggestion: Suggestion;
  /** Labelling only: suggestions never run, so this just informs the UI. */
  safety: StatementKind | null;
};

/** What a batch did. */
export type ApplyOutcome = {
  /** Statements that ran. */
  applied: Int64;
  /** Rows the database reports as changed. `None` when it cannot say (ClickHouse mutations). */
  rows_affected: Int64 | null;
  /** All changes were applied atomically (false for databases without transactions). */
  atomic: boolean;
  /**
   * The user had a transaction open in the session, so the changes are part of it and are
   * not committed: only the user's `COMMIT` keeps them.
   */
  in_open_transaction: boolean;
};

export type SavedQuery = {
  id: SavedQueryId;
  name: string;
  text: string;
  /** The connection it was written for (a hint for where to open it), if any. */
  connection: ConnectionId | null;
  updated_at: SystemTime;
};

export type DestinationInfo = {
  name: string;
  kind: string;
  location: string;
  /** Whether the user can edit it in the app (those from `fathom.toml` cannot). */
  editable: boolean;
  /** The non-secret settings, for the edit form. */
  settings: Record<string, string>;
};

/** How an export ended. */
export type ExportOutcome =
  | { Done: ExportDone }
  /** Stopped on request (or because its connection was closed); no file was left. */
  | "Cancelled"
  /** Failed; no file was left. */
  | { Failed: string };

/** What a backup dialog needs for one database. */
export type BackupOptions = {
  capabilities: BackupCapabilities;
  /** The tables that can be chosen, when the engine lets them be chosen. */
  tables: TableName[];
};

export type RestorePhase =
  /** Checking the whole file before anything is changed. */
  | "Verifying"
  | "Restoring";

/** How a backup ended. */
export type BackupOutcome =
  | { Done: BackupDone }
  /** No file was left. */
  | "Cancelled"
  | { Failed: string };

/** How a restore ended. The messages say what was left behind. */
export type RestoreOutcome =
  | { Done: RestoreDone }
  | { Cancelled: string }
  | { Failed: string };

export type BackupList = {
  /** Newest first. */
  entries: BackupEntry[];
  /** Not all of the folder was looked at. */
  truncated: boolean;
};

/** What a restore would meet, for the dialog. The restore itself checks everything again. */
export type RestoreCheck = {
  manifest: Manifest;
  /** What has to be typed before the restore may overwrite (`None`: nothing to type). */
  confirm: string | null;
  /** Why this restore is refused. */
  refusal: string | null;
  warnings: string[];
  /** Owners and privileges can be restored for this backup. */
  can_restore_owners: boolean;
};

/**
 * One backup made from this installation: extra information only. Backups themselves are found
 * by their manifests in storage.
 */
export type BackupRecord = {
  connection_id: ConnectionId;
  database: string;
  engine: string;
  /** The storage connection's name. */
  destination: string;
  /** The backup's folder there (empty when it failed before there was one). */
  path: string;
  content: BackupContent;
  started_at: SystemTime;
  size: Int64;
  /** `None` when it succeeded. */
  error: string | null;
};

/** The files under a folder. */
export type Listing = {
  /** Ordered by path. */
  files: StoredFile[];
  /** There were more than the limit asked for. */
  truncated: boolean;
};

export type SuggestionKind =
  | "Keyword"
  | "Function"
  | "Schema"
  | "Table"
  | "View"
  | "Column"
  /** A ready-made join: a condition, or a table with its condition. */
  | "Join"
  /** Free-form text from an LLM (inline suggestions). */
  | "Inline"
  /** A common table expression of the statement. */
  | "Cte"
  /** A table alias, table name or output column name used in the statement. */
  | "Alias"
  | "Snippet"
  /** Replaces `*` with the column list. */
  | "Expand"
  /** A type name. */
  | "Type"
  /** A name that occurs in the statement, offered while the schema is not loaded. */
  | "Name";

export type SuggestionSource =
  /** Computed on this machine from the cached schema. */
  | "Local"
  /** Produced by an LLM (inline suggestions, M7b). */
  | "Llm";

/**
 * Identifies a database kind by string id (for example `"postgres"`). Deliberately not a closed
 * enum, so adding a database never touches the domain crate.
 */
export type DriverKind = string;

/** Key under which a secret is stored in the `SecretStore`. */
export type SecretRef = string;

export type ModelId = string;

/** What the user asked the assistant to do, with owned data so it can cross threads. */
export type AiTask =
  | { Generate: {
    question: string;
    current_sql: string | null;
  } }
  | { Explain: {
    sql: string;
  } }
  | { Optimize: {
    sql: string;
  } }
  | { Fix: {
    sql: string;
    error: string;
  } }
  | { Chat: {
    history: ChatMessage[];
    question: string;
  } };

/** Which colour scheme to use. `System` follows the operating system. */
export type ThemePreference =
  | "Light"
  | "Dark"
  | "System";

/** One staged change to one row. */
export type RowChange =
  | { Update: {
    /** Primary key column and value pairs that identify the row. */
    key: ([string, Value])[];
    /** Column and new value pairs. */
    set: ([string, Value])[];
  } }
  | { Delete: {
    key: ([string, Value])[];
  } };

export type BackupContent =
  /** Definitions and data. */
  | "full"
  | "schema_only"
  | "data_only";

/**
 * A table (or view) of a database. `schema` is the database itself where an engine has no
 * schemas of its own.
 */
export type TableName = {
  schema: string;
  name: string;
};

export type RestoreMode =
  /** A database that does not exist yet, created for the restore. */
  | "NewDatabase"
  | "Existing";

export type LimitStyle =
  /** `... LIMIT n` */
  | "Limit"
  /** `... FETCH FIRST n ROWS ONLY` */
  | "FetchFirst"
  /** `SELECT TOP n ...` */
  | "Top";

/** How a server's databases relate to one session. */
export type DatabaseModel =
  /** There is exactly one database and nothing to choose (a SQLite file). */
  | "Single"
  /** A session sees only the database it is connected to (PostgreSQL). */
  | "Isolated"
  /** A session sees every database, each as a schema (MySQL, ClickHouse). */
  | "Shared";

/** A built-in function with its signature, with owned data. */
export type FunctionInfo = {
  name: string;
  params: string[];
  returns: string;
};

/** A storage kind a front end may add, and its form. */
export type StorageKindForm = {
  kind: string;
  label: string;
  fields: FormField[];
};

/** An action whose shortcuts the server's `[keys]` replaced (none: it has no shortcut). */
export type KeyOverride = {
  /** The action's name in `fathom.toml`, such as `run_query`. */
  action: string;
  shortcuts: KeyCombo[];
};

/** What a job does. */
export type JobKind =
  | "Export"
  | "Backup"
  | "Restore";

/** Where a job is. */
export type JobStatus =
  /** Waiting for a free slot. */
  | "Queued"
  | { Running: {
    /** An export that runs in a tab's session, and ends if that session does. */
    holds_session: boolean;
  } }
  | { Exported: ExportOutcome }
  | { BackedUp: BackupOutcome }
  | { Restored: RestoreOutcome };

/** One database of a server, as listed for the current user. */
export type DatabaseInfo = {
  name: string;
  /** The current user may connect to it. */
  accessible: boolean;
  /** It belongs to the server itself (`template1`, `mysql`, `system`, ...). */
  system: boolean;
};

export type Catalog = {
  name: string;
  schemas: Schema[];
};

export type ResultColumn = {
  name: string;
  data_type: DataType;
};

/**
 * A typed result cell.
 *
 * In messages (see [`crate::wire`]): `"Null"`, `{"Bool":true}`, `{"Int":"-9223372036854775808"}`
 * (digits in a string), `{"Float":1.5}` or `{"Float":"NaN"}`, `{"Decimal":"0.10"}`,
 * `{"Text":"a"}`, `{"Bytes":"AAE="}` (base64), `{"Temporal":"2026-01-02T03:04:05"}` and
 * `{"Json":"{...}"}`. An integer that does not fit 64 signed bits (a `UInt64` near its top)
 * arrives from an adapter as a `Decimal`.
 */
export type Value =
  | "Null"
  | { Bool: boolean }
  | { Int: Int64 }
  | { Float: Float }
  /** Exact numeric kept as text to avoid precision loss. */
  | { Decimal: string }
  | { Text: string }
  | { Bytes: Base64 }
  /**
   * Date, time or timestamp in ISO-8601 text form: with or without a zone, with up to
   * nanoseconds and a range wider than a JavaScript `Date`'s precision, so show it as text.
   */
  | { Temporal: string }
  /** JSON document as text. */
  | { Json: string };

export type SafetyReport = {
  /** One entry per statement, in order. */
  statements: StatementKind[];
  /** Why the SQL could not be fully parsed, if so. */
  parse_error: string | null;
};

export type Usage = {
  input_tokens: number;
  output_tokens: number;
};

export type ChatMessage = {
  role: Role;
  content: string;
};

/** Ordered by risk: later variants are more dangerous. */
export type StatementKind =
  /** Only reads data (`SELECT`, `SHOW`, `EXPLAIN` without `ANALYZE`, ...). */
  | "Read"
  /** Changes data (`INSERT`, `UPDATE`, `DELETE`, `MERGE`, `COPY`, `SELECT ... INTO`, ...). */
  | "Write"
  /** Changes structure (`CREATE`, `ALTER`, `DROP`, `TRUNCATE`, ...). */
  | "Ddl"
  /** Permissions, session and transaction control, procedure calls. */
  | "Admin"
  /** Could not be parsed or recognised; treated as unsafe. */
  | "Unknown";

/** A finished export. */
export type ExportDone = {
  /** Where the file ended up (a path, an `s3://` URL, ...), for display. */
  location: string;
  rows: Int64;
  bytes: Int64;
  /** More rows existed than the configured cap allowed. */
  truncated: boolean;
};

/** What an engine supports. A front end offers only this. */
export type BackupCapabilities = {
  contents: BackupContent[];
  choose_tables: boolean;
  /** The first is the default. */
  formats: DumpFormat[];
  /** Restoring can also restore owners and privileges (off by default). */
  restore_owners: boolean;
  /** Things to tell the user when backing up. */
  notes: string[];
};

export type BackupDone = {
  /** The backup's folder in the storage. */
  path: string;
  /** Where the data file is, for display. */
  location: string;
  size: Int64;
  warnings: string[];
};

export type RestoreDone = {
  warnings: string[];
};

/** One backup found in storage. */
export type BackupEntry = {
  path: string;
  /** `Err`: why it cannot be used. */
  manifest: Result<Manifest, string>;
};

/**
 * What is written beside a backup, last: without it a backup is incomplete. It holds no host
 * names, user names or secrets.
 */
export type Manifest = {
  format_version: number;
  /** The kind of server the backup was made from ("postgres", "mariadb", ...). */
  engine: string;
  server_version: string;
  /** The dump tool and its version, where one was used. */
  tool_version: string | null;
  fathom_version: string;
  database: string;
  content: BackupContent;
  /** The chosen tables; empty means the whole database. */
  tables: TableName[];
  /** When the backup was made, UTC, RFC 3339. */
  created_at: string;
  /** The [`DumpFormat::id`]. */
  dump_format: string;
  /** The data file, in the manifest's folder. */
  data_file: string;
  /** Bytes of the data file. Text in messages, a number in `manifest.json`. */
  size: Int64;
  /** Of the data file, lower-case hex. */
  sha256: string;
  /** What the engine needs to restore (character set, encoding, ...). */
  properties: Record<string, string>;
  warnings: string[];
};

/** A file found by [`FileStorage::list`]. */
export type StoredFile = {
  /** Relative to the storage's root (not to the listed folder). */
  path: string;
  size: Int64;
  modified: SystemTime | null;
};

/** One input of the form of a storage kind, with owned data so it can be sent to a front end. */
export type FormField = {
  key: string;
  label: string;
  secret: boolean;
  required: boolean;
  hint: string;
  /** The only values allowed (empty: free text). `""` stands for "not set". */
  choices: string[];
};

/**
 * A key with its modifiers, by the names `[keys]` uses. `command` is Control, or Command on
 * macOS.
 */
export type KeyCombo = {
  command: boolean;
  alt: boolean;
  shift: boolean;
  key: string;
};

export type Schema = {
  name: string;
  tables: Table[];
};

/** Database-reported type name (for example `"varchar(255)"`), kept as text so every database fits. */
export type DataType = string;

export type Role =
  | "System"
  | "User"
  | "Assistant";

/** One way an engine can write a backup. */
export type DumpFormat = {
  /** Stored in the manifest. */
  id: string;
  label: string;
  /** The name of the data file (without `.gz`). */
  file_name: string;
  /** The data file is gzipped on top of what the engine writes. */
  gzip: boolean;
};

export type Table = {
  name: string;
  kind: TableKind;
  columns: Column[];
  primary_key: string[];
  indexes: Index[];
  foreign_keys: ForeignKey[];
};

export type TableKind =
  | "Table"
  | "View";

export type Column = {
  name: string;
  data_type: DataType;
  nullable: boolean;
  default: string | null;
};

export type Index = {
  name: string;
  columns: string[];
  unique: boolean;
};

export type ForeignKey = {
  name: string;
  columns: string[];
  referenced_schema: string | null;
  referenced_table: string;
  referenced_columns: string[];
};
