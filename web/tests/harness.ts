// What the presenter tests of `ui/client-core` set up, for the stores: a recording server, the
// real WebAssembly engine, and helpers with the same names.
import { PROTOCOL_VERSION } from "@protocol";
import type {
  Command,
  ConnectionProfile,
  DatabaseModel,
  DialectInfo,
  Event,
  QueryResult,
  SchemaTree,
  Table,
  Welcome,
} from "@protocol";
import { readFileSync } from "node:fs";
import { createPinia, setActivePinia } from "pinia";
import server from "@fixtures/server.json";
import type { CommandName } from "@/protocol/frames";
import { bodyOf, tag } from "@/protocol/frames";
import { ANSI, loadSqlToolsSync } from "@/sql/engine";
import { useCompletion } from "@/stores/completion";
import { useConnections } from "@/stores/connections";
import { closeAllEngines } from "@/stores/engines";
import { handle } from "@/stores/events";
import { useGrid } from "@/stores/grid";
import { useLayout } from "@/stores/layout";
import { useSaved } from "@/stores/saved";
import { setTransport, useServer } from "@/stores/server";
import { useWorkspace } from "@/stores/workspace";

loadSqlToolsSync(readFileSync(new URL("../../apps/sql-wasm/pkg/sql_wasm_bg.wasm", import.meta.url)));

const functions = (server.Welcome.Welcome.dialects[0] as unknown as DialectInfo).functions;

export function dialect(kind: string, databases: DatabaseModel, name = "ansi"): DialectInfo {
  return { ...ANSI, kind, name, databases, functions };
}

export function profile(name = "main", kind = "postgres"): ConnectionProfile {
  return {
    id: crypto.randomUUID(),
    name,
    driver_kind: kind,
    host: "localhost",
    port: null,
    database: null,
    username: "",
    secret_ref: null,
    options: {},
  };
}

export interface Harness {
  sent: Command[];
  /** The commands since the last call. */
  take(): Command[];
  handle(event: Event): void;
  online: boolean;
  server: ReturnType<typeof useServer>;
  w: ReturnType<typeof useWorkspace>;
  connections: ReturnType<typeof useConnections>;
  grid: ReturnType<typeof useGrid>;
  completion: ReturnType<typeof useCompletion>;
  saved: ReturnType<typeof useSaved>;
  layout: ReturnType<typeof useLayout>;
}

export function setup(dialects: DialectInfo[] = [dialect("postgres", "Single")]): Harness {
  closeAllEngines();
  setActivePinia(createPinia());
  const sent: Command[] = [];
  const h = {
    sent,
    take: () => sent.splice(0),
    handle,
    online: true,
  } as Harness;
  setTransport({
    send: (command) => {
      if (h.online) sent.push(command);
      return h.online;
    },
  });
  Object.assign(h, {
    server: useServer(),
    w: useWorkspace(),
    connections: useConnections(),
    grid: useGrid(),
    completion: useCompletion(),
    saved: useSaved(),
    layout: useLayout(),
  });
  const welcome: Welcome = {
    version: PROTOCOL_VERSION,
    dialects,
    llm_providers: [],
    host: { hosted: true, secrets_persist: true, storage_kinds: [] },
    keys: { overrides: [], problems: [] },
  };
  h.server.welcome = welcome;
  h.server.link = { kind: "ready", welcome };
  return h;
}

/** The bodies of the commands of one name. */
export function named<K extends CommandName>(commands: Command[], name: K) {
  return commands.filter((c) => tag(c) === name).map((c) => bodyOf(c, name)!);
}

export function names(commands: Command[]): string[] {
  return commands.map((c) => tag(c));
}

/** One connection opened and one tab selected. */
export function connected(h: Harness = setup(), of = profile()) {
  h.handle({ Connections: { Ok: [of] } });
  h.connections.connect(of.id);
  h.handle({ Connected: { connection: of.id, result: { Ok: 1 } } });
  const tab = h.w.selected!;
  h.take();
  return { h, id: of.id, session: 1, tab };
}

export function result(rows = 0, partial: Partial<QueryResult> = {}): QueryResult {
  return {
    columns: [{ name: "n", data_type: "int" }],
    rows: Array.from({ length: rows }, () => [{ Int: "1" }]),
    rows_affected: null,
    elapsed: { secs: 0, nanos: 0 },
    truncated: false,
    ...partial,
  };
}

export function table(name: string, columns: string[] = [], primaryKey: string[] = []): Table {
  return {
    name,
    kind: "Table",
    columns: columns.map((c) => ({ name: c, data_type: "text", nullable: true, default: null })),
    primary_key: primaryKey,
    indexes: [],
    foreign_keys: [],
  };
}

export function tree(...schemas: [string, Table[]][]): SchemaTree {
  return {
    catalogs: [{ name: "db", schemas: schemas.map(([name, tables]) => ({ name, tables })) }],
    search_path: [],
  };
}

export const schema = () => tree(["public", [table("customers", ["email"])]]);

export function withSchema(h?: Harness) {
  const c = connected(h);
  c.h.handle({ Schema: { session: 1, result: { Ok: schema() } } });
  return c;
}

export function keyedSchema(): SchemaTree {
  const customers = table("customers", ["id", "name", "plan"], ["id"]);
  customers.columns[0]!.data_type = "integer";
  return tree(["public", [customers]]);
}

export function customersResult(): QueryResult {
  const row = (id: string, name: string, plan: string | null) => [
    { Int: id },
    { Text: name },
    plan === null ? ("Null" as const) : { Text: plan },
  ];
  return result(0, {
    columns: ["id", "name", "plan"].map((name) => ({ name, data_type: "text" })),
    rows: [row("1042", "Olivia", "Free"), row("1041", "Liam", null), row("1040", "Emma", "Pro")],
  });
}

/** A tab that ran `sql` against a connection whose schema has the keyed `customers` table. */
export function gridReady(sql = "SELECT * FROM public.customers", readOnly = false) {
  const h = setup();
  const of = profile();
  if (readOnly) of.options.read_only = "true";
  const c = connected(h, of);
  h.handle({ Schema: { session: 1, result: { Ok: keyedSchema() } } });
  h.w.setText(c.tab, sql);
  h.w.run(c.tab);
  h.handle({ QueryFinished: { tab: c.tab, result: { Ok: customersResult() } } });
  h.take();
  return c;
}

export function edit(h: Harness, tab: number, row: number, col: number, text: string): void {
  h.grid.beginEdit(tab, row, col);
  h.w.tab(tab)!.grid.draft = text;
  h.grid.commitEdit(tab);
}
