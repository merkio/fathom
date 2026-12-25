// `sql-tools` as WebAssembly: completion, signature help, diagnostics, highlighting and the
// reading of statements. One engine per session, its schema indexed once per load.
import type {
  Completion,
  CompletionRequest,
  Diagnostic,
  DialectInfo,
  EditableTable,
  HighlightSpan,
  SchemaTree,
  SignatureHelp,
  SqlClassification,
} from "@protocol";
import init, { initSync, SqlEngine } from "@sql-wasm";

export interface Engine {
  loadSchema(schema: SchemaTree | null): void;
  setRecent(queries: string[]): void;
  complete(request: CompletionRequest): Completion;
  signatureHelp(request: CompletionRequest): SignatureHelp | null;
  diagnose(request: CompletionRequest): Diagnostic[];
  highlight(sql: string): HighlightSpan[];
  classify(sql: string): SqlClassification;
  editableSource(sql: string, defaultSchema: string | null): EditableTable | null;
  quoteIdentifier(name: string): string;
  free(): void;
}

/** Loads the module; once, before the first engine is made. */
export async function loadSqlTools(wasmUrl: string): Promise<void> {
  await init({ module_or_path: wasmUrl });
}

/** The same from bytes, for tests. */
export function loadSqlToolsSync(bytes: BufferSource): void {
  initSync({ module: bytes });
}

export function createEngine(dialect: DialectInfo): Engine {
  const engine = new SqlEngine(JSON.stringify(dialect));
  // eslint-disable-next-line @typescript-eslint/no-unnecessary-type-parameters -- names what the module returns
  const parsed = <T>(json: string): T => JSON.parse(json) as T;
  return {
    loadSchema: (schema) => engine.loadSchema(JSON.stringify(schema)),
    setRecent: (queries) => engine.setRecent(JSON.stringify(queries)),
    complete: (request) => parsed(engine.complete(JSON.stringify(request))),
    signatureHelp: (request) => parsed(engine.signatureHelp(JSON.stringify(request))),
    diagnose: (request) => parsed(engine.diagnose(JSON.stringify(request))),
    highlight: (sql) => parsed(engine.highlight(sql)),
    classify: (sql) => parsed(engine.classify(sql)),
    editableSource: (sql, defaultSchema) => parsed(engine.editableSource(sql, defaultSchema)),
    quoteIdentifier: (name) => engine.quoteIdentifier(name),
    free: () => engine.free(),
  };
}

/** For text that belongs to no connection. */
export const ANSI: DialectInfo = {
  kind: "ansi",
  name: "ansi",
  identifier_quote: '"',
  quote_mixed_case: true,
  limit_style: "FetchFirst",
  databases: "Single",
  keywords: ["SELECT", "FROM", "WHERE", "JOIN", "ON", "GROUP", "ORDER", "BY"],
  functions: [],
};
