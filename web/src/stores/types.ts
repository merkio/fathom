// The presenter's state, as in `ui/client-core/src/presenter`.
import type {
  DatabaseModel,
  Diagnostic,
  DialectInfo,
  EditableTable,
  QueryResult,
  SchemaTree,
  Suggestion,
} from "@protocol";

export type Load<T> = { kind: "loading" } | { kind: "ready"; value: T } | { kind: "failed"; error: string };

export interface OpenSession {
  session: number;
  connection: string;
  name: string;
  dialect: DialectInfo;
  schema: Load<SchemaTree>;
  /** `null` for single-database engines, and until the server said which one. */
  database: string | null;
  /** `LoadDatabases` commands not yet answered. */
  listsInFlight: number;
  /** A script with `USE` ran here: nothing runs until the server says the database again. */
  usePending: boolean;
  /** Temporary tables made by statements run here, which introspection does not list. */
  temporaryTables: string[];
}

export type TabState =
  | { kind: "idle" }
  | { kind: "running" }
  | { kind: "done"; result: QueryResult }
  | { kind: "failed"; error: string };

/** A position in a tab's text (cursor and length), to tell when popup state is stale. */
export type Anchor = readonly [number, number];

export interface Asked {
  text: string;
  cursor: number;
  generation: number;
}

export interface Snippet {
  stops: { start: number; end: number }[];
  current: number;
  /** The text the stops are offsets into. */
  text: string;
  /** The current stop has been typed in; until then the popup stays out of Tab's way. */
  typed: boolean;
}

export interface CompletionState {
  selected: number;
  selectedFor: Anchor | null;
  navigated: Anchor | null;
  dismissed: Anchor | null;
  requested: Anchor | null;
  suggestions: { asked: Asked; list: Suggestion[] } | null;
  diagnostics: { asked: Asked; list: Diagnostic[] } | null;
  snippet: Snippet | null;
}

export interface GridState {
  /** `undefined`: not checked yet for this result. */
  source: EditableTable | null | undefined;
  selected: Set<number>;
  /** New text per `"row,column"`. */
  edits: Map<string, string>;
  deleted: Set<number>;
  editing: { row: number; col: number } | null;
  draft: string;
  reviewOpen: boolean;
  filter: string;
  filterOpen: boolean;
  applying: boolean;
}

export interface Tab {
  id: number;
  connection: string;
  /** `null` while its database is not open. */
  session: number | null;
  /** The database it shows. SQL never runs in another one. */
  database: string | null;
  switching: string | null;
  /** The database the statement last sent for execution ran in. */
  ranIn: string | null;
  title: string;
  text: string;
  executed: string;
  state: TabState;
  completion: CompletionState;
  grid: GridState;
  saved: string | null;
  savedText: string;
}

export function newCompletion(): CompletionState {
  return {
    selected: 0,
    selectedFor: null,
    navigated: null,
    dismissed: null,
    requested: null,
    suggestions: null,
    diagnostics: null,
    snippet: null,
  };
}

export function newGrid(): GridState {
  return {
    source: undefined,
    selected: new Set(),
    edits: new Map(),
    deleted: new Set(),
    editing: null,
    draft: "",
    reviewOpen: false,
    filter: "",
    filterOpen: false,
    applying: false,
  };
}

export function hasPending(grid: GridState): boolean {
  return grid.edits.size > 0 || grid.deleted.size > 0;
}

export function sameAnchor(a: Anchor | null, b: Anchor | null): boolean {
  return a !== null && b !== null && a[0] === b[0] && a[1] === b[1];
}

export function model(open: OpenSession): DatabaseModel {
  return open.dialect.databases;
}
