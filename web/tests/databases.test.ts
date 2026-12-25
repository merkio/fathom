// Ported from `presenter/tests/databases.rs`: databases, switching, `USE`, stored tabs.
import type { Command, DatabaseList, SavedTab } from "@protocol";
import { describe, expect, it } from "vitest";
import {
  connected,
  customersResult,
  dialect,
  edit,
  keyedSchema,
  named,
  profile,
  result,
  setup,
  table,
  tree,
  type Harness,
} from "./harness";

const info = (name: string, accessible = true, system = false) => ({ name, accessible, system });

/** `app`, `shop`, an empty one, one without access and a system one. */
const list = (current: string | null): DatabaseList => ({
  current,
  databases: [
    info("app"),
    info("empty"),
    info("locked", false),
    info("shop"),
    info("sys", true, true),
  ],
});

const users = (name = "users") => table(name, ["id"], ["id"]);

interface Server {
  h: Harness;
  id: string;
  tab: number;
}

const DIALECTS = () => [
  dialect("postgres", "Isolated"),
  dialect("mysql", "Shared"),
  dialect("sqlite", "Single"),
];

/** Connected to `app`, nothing loaded yet. */
function server(kind: string, database: string | null): Server {
  const h = setup(DIALECTS());
  const of = profile("main", kind);
  of.database = database;
  h.handle({ Connections: { Ok: [of] } });
  h.connections.connect(of.id);
  h.handle({ Connected: { connection: of.id, result: { Ok: 1 } } });
  return { h, id: of.id, tab: h.w.selected! };
}

function ready(kind: string): Server {
  const s = server(kind, "app");
  s.h.handle({ Databases: { session: 1, result: { Ok: list("app") } } });
  const schema =
    kind === "mysql"
      ? tree(["app", [users()]], ["shop", [users("orders")]])
      : tree(["public", [users()]]);
  s.h.handle({ Schema: { session: 1, result: { Ok: schema } } });
  s.h.take();
  return s;
}

const opened = (s: Server, database: string, session: number) =>
  s.h.handle({
    DatabaseOpened: { connection: s.id, database, result: { Ok: session } },
  });

const tab = (s: Server, id = s.tab) => s.h.w.tab(id)!;
const text = (s: Server, id: number, sql: string) => s.h.w.setText(id, sql);
const executes = (c: Command[]) => named(c, "Execute").map((e) => [e.session, e.text]);
const opens = (c: Command[]) => named(c, "OpenDatabase").map((o) => o.database);
const nodes = (s: Server) => s.h.layout.explorerDatabases(s.id)!;
const nodeNames = (s: Server) => nodes(s).map((n) => n.name);
const node = (s: Server, name: string) => nodes(s).find((n) => n.name === name)!;
const state = (s: Server, name: string) => node(s, name).state;

describe("databases of a server", () => {
  it("are asked for on connecting, with the stored tabs", () => {
    const s = server("postgres", "app");
    const commands = s.h.take();
    expect(commands.slice(-2)).toEqual([{ LoadDatabases: 1 }, { LoadTabs: s.id }]);
    expect(tab(s).database).toBe("app");
  });

  it("tell which one the session is in", () => {
    const s = server("postgres", null);
    expect(tab(s).database).toBeNull();
    s.h.handle({ Databases: { session: 1, result: { Ok: list("postgres") } } });
    expect(tab(s).database).toBe("postgres");
    expect(s.h.w.open[0]!.database).toBe("postgres");
  });

  it("are opened once when switched to, and nothing runs meanwhile", () => {
    const s = ready("postgres");
    text(s, s.tab, "select 1");
    const other = s.h.w.newTab(1)!;
    s.h.take();
    s.h.w.switchDatabase(s.tab, "shop");
    s.h.w.switchDatabase(other, "shop");
    s.h.w.switchDatabase(s.tab, "shop");
    expect(opens(s.h.take())).toEqual(["shop"]);
    s.h.w.run(s.tab);
    expect(executes(s.h.take())).toEqual([]);
    expect(tab(s).database).toBe("app");

    opened(s, "shop", 2);
    for (const id of [s.tab, other]) {
      expect(tab(s, id)).toMatchObject({ session: 2, database: "shop", switching: null });
    }
    s.h.take();
    s.h.w.run(s.tab);
    expect(executes(s.h.take())).toEqual([[2, "select 1"]]);
    s.h.w.switchDatabase(other, "app");
    expect(opens(s.h.take())).toEqual([]);
    expect(tab(s, other).session).toBe(1);
  });

  it("leave the tab where it was when the switch fails", () => {
    const s = ready("postgres");
    text(s, s.tab, "select 1");
    s.h.w.switchDatabase(s.tab, "shop");
    s.h.handle({
      DatabaseOpened: { connection: s.id, database: "shop", result: { Err: "permission denied" } },
    });
    expect(tab(s)).toMatchObject({ session: 1, database: "app", switching: null });
    expect(s.h.server.status?.text).toContain("permission denied");
    expect(state(s, "shop")).toEqual({ kind: "failed", error: "permission denied" });
    s.h.take();
    s.h.w.run(s.tab);
    expect(executes(s.h.take())[0]![0]).toBe(1);
  });

  it("cannot be switched while a query runs", () => {
    const s = ready("postgres");
    text(s, s.tab, "select 1");
    s.h.w.run(s.tab);
    s.h.take();
    s.h.w.switchDatabase(s.tab, "shop");
    expect(s.h.take()).toEqual([]);
    expect(tab(s).switching).toBeNull();
    expect(s.h.server.status?.text).toContain("finish");
  });
});

/** A tab with a result and one staged edit. */
function withStagedEdit(): Server {
  const s = ready("postgres");
  s.h.handle({ Schema: { session: 1, result: { Ok: keyedSchema() } } });
  text(s, s.tab, "SELECT * FROM public.customers");
  s.h.w.run(s.tab);
  s.h.handle({ QueryFinished: { tab: s.tab, result: { Ok: customersResult() } } });
  edit(s.h, s.tab, 0, 1, "Olive");
  s.h.take();
  return s;
}

describe("staged edits and switching", () => {
  it("are dropped only after confirming, and only once the switch happens", () => {
    const s = withStagedEdit();
    s.h.w.switchDatabase(s.tab, "shop");
    expect(s.h.w.confirmSwitch).toEqual({ tab: s.tab, database: "shop" });
    expect(s.h.take()).toEqual([]);
    s.h.w.cancelDatabaseSwitch();
    expect(tab(s).grid.edits.size).toBe(1);

    s.h.w.switchDatabase(s.tab, "shop");
    s.h.w.confirmDatabaseSwitch();
    expect(opens(s.h.take())).toEqual(["shop"]);
    expect(tab(s).grid.edits.size).toBe(1);
    // Nothing can be applied to the old database while the tab waits.
    s.h.grid.apply(s.tab);
    expect(s.h.take()).toEqual([]);

    opened(s, "shop", 2);
    expect(tab(s).grid.edits.size).toBe(0);
    expect(tab(s).state.kind).toBe("idle");
  });

  it("survive a failed switch", () => {
    const s = withStagedEdit();
    s.h.w.switchDatabase(s.tab, "shop");
    s.h.w.confirmDatabaseSwitch();
    s.h.handle({
      DatabaseOpened: { connection: s.id, database: "shop", result: { Err: "down" } },
    });
    expect(tab(s).grid.edits.size).toBe(1);
    expect(tab(s).state.kind).toBe("done");
  });
});

describe("closing", () => {
  it("disconnects every session, and one that arrives late", () => {
    const s = ready("postgres");
    s.h.w.switchDatabase(s.tab, "shop");
    opened(s, "shop", 2);
    s.h.w.switchDatabase(s.tab, "empty");
    s.h.take();
    s.h.w.disconnect(2);
    expect(named(s.h.take(), "Disconnect")).toEqual([1, 2]);
    s.h.w.openDatabase(s.id, "empty");
    expect(opens(s.h.take())).toEqual([]);
    s.h.handle({ Disconnected: 1 });
    s.h.handle({ Disconnected: 2 });
    expect(s.h.w.open).toHaveLength(0);
    expect(s.h.w.tabs).toHaveLength(0);
    s.h.take();
    opened(s, "empty", 3);
    expect(s.h.w.open).toHaveLength(0);
    expect(s.h.take()).toEqual([{ Disconnect: 3 }]);
  });

  it("of one database keeps its tabs, which reopen it", () => {
    const s = ready("postgres");
    expect(s.h.w.canCloseDatabase(s.id, "app")).toBe(false);
    s.h.w.switchDatabase(s.tab, "shop");
    opened(s, "shop", 2);
    text(s, s.tab, "select 1");
    s.h.take();
    s.h.w.closeDatabase(s.id, "shop");
    expect(s.h.take()).toEqual([{ Disconnect: 2 }]);
    s.h.handle({ Disconnected: 2 });
    expect(tab(s)).toMatchObject({ session: null, database: "shop" });
    expect(state(s, "shop")).toEqual({ kind: "closed" });
    s.h.w.run(s.tab);
    const commands = s.h.take();
    expect(opens(commands)).toEqual(["shop"]);
    expect(executes(commands)).toEqual([]);
  });
});

describe("the default database", () => {
  it("is saved and updates the profile", () => {
    const s = ready("postgres");
    expect(s.h.w.canSetDefault(s.tab)).toBe(false);
    s.h.w.switchDatabase(s.tab, "shop");
    opened(s, "shop", 2);
    s.h.take();
    expect(s.h.w.canSetDefault(s.tab)).toBe(true);
    s.h.w.setDefaultDatabase(s.tab);
    expect(named(s.h.take(), "SetDefaultDatabase")[0]?.database).toBe("shop");
    const saved = { ...s.h.connections.list[0]!, database: "shop" };
    s.h.handle({ DefaultDatabaseSaved: { Ok: saved } });
    expect(s.h.connections.list[0]!.database).toBe("shop");
    expect(s.h.w.canSetDefault(s.tab)).toBe(false);
    s.h.handle({ DefaultDatabaseSaved: { Err: "disk" } });
    expect(s.h.server.status?.text).toContain("disk");
  });

  it("is not offered by single-database engines", () => {
    const s = server("sqlite", "/tmp/a.db");
    s.h.handle({
      Databases: { session: 1, result: { Ok: { current: "main", databases: [info("main")] } } },
    });
    s.h.take();
    expect(tab(s).database).toBeNull();
    expect(s.h.w.databasesForTab(s.tab, false)).toEqual([]);
    expect(s.h.w.canSetDefault(s.tab)).toBe(false);
    expect(s.h.layout.explorerDatabases(s.id)).toBeNull();
    s.h.w.switchDatabase(s.tab, "main");
    expect(s.h.take()).toEqual([]);
  });
});

describe("USE", () => {
  it("alone switches the tab on a shared engine instead of running", () => {
    const s = ready("mysql");
    text(s, s.tab, "USE shop;");
    s.h.w.run(s.tab);
    const commands = s.h.take();
    expect(executes(commands)).toEqual([]);
    expect(opens(commands)).toEqual(["shop"]);
    opened(s, "shop", 2);
    expect(tab(s).database).toBe("shop");
  });

  it("runs as written where databases are isolated", () => {
    const s = ready("postgres");
    text(s, s.tab, "USE shop");
    s.h.w.run(s.tab);
    expect(executes(s.h.take())).toHaveLength(1);
  });

  it("in a script holds everything back until the database is known", () => {
    const s = ready("mysql");
    const other = s.h.w.newTab(1)!;
    text(s, s.tab, "USE shop; SELECT 1");
    text(s, other, "SELECT 2");
    s.h.take();
    s.h.w.run(s.tab);
    expect(executes(s.h.take())).toHaveLength(1);
    s.h.w.run(other);
    expect(executes(s.h.take())).toEqual([]);

    s.h.handle({ QueryFinished: { tab: s.tab, result: { Err: "half way" } } });
    expect(named(s.h.take(), "LoadDatabases")).toContain(1);
    s.h.w.run(other);
    expect(executes(s.h.take())).toEqual([]);

    s.h.handle({ Databases: { session: 1, result: { Ok: list("shop") } } });
    for (const id of [s.tab, other]) expect(tab(s, id).database).toBe("shop");
    s.h.w.run(other);
    expect(executes(s.h.take())).toHaveLength(1);
  });

  it("is refused while another tab uses the session", () => {
    const s = ready("mysql");
    const other = s.h.w.newTab(1)!;
    text(s, s.tab, "SELECT sleep(9)");
    text(s, other, "USE shop; SELECT 1");
    s.h.w.run(s.tab);
    s.h.take();
    s.h.w.run(other);
    expect(s.h.take()).toEqual([]);
  });
});

describe("the explorer", () => {
  it.each([
    ["postgres", "CREATE DATABASE x"],
    ["mysql", "DROP DATABASE x"],
  ])("reloads the list after %s ran %s", (kind, sql) => {
    const s = ready(kind);
    text(s, s.tab, sql);
    s.h.w.run(s.tab);
    s.h.take();
    s.h.handle({ QueryFinished: { tab: s.tab, result: { Ok: result() } } });
    expect(named(s.h.take(), "LoadDatabases")).toContain(1);
  });

  it("hides system and inaccessible databases unless asked", () => {
    const s = ready("postgres");
    const names = () =>
      s.h.w.databasesForTab(s.tab, s.h.layout.prefs.all_databases).map((d) => d.name);
    expect(names()).toEqual(["app", "empty", "shop"]);
    expect(nodeNames(s)).toEqual(["app", "empty", "shop"]);
    s.h.layout.toggle("all_databases");
    expect(named(s.h.take(), "SaveUiPrefs")[0]?.all_databases).toBe(true);
    expect(names()).toEqual(["app", "empty", "locked", "shop", "sys"]);
    expect(nodeNames(s)).toHaveLength(5);
    s.h.layout.resetLayout();
    expect(s.h.layout.prefs.all_databases).toBe(true);
  });

  it("opens an isolated database when expanded and shows its own schemas", () => {
    const s = ready("postgres");
    expect(state(s, "app").kind).toBe("ready");
    expect(state(s, "shop").kind).toBe("closed");
    s.h.w.openDatabase(s.id, "shop");
    s.h.w.openDatabase(s.id, "shop");
    expect(state(s, "shop").kind).toBe("opening");
    expect(opens(s.h.take())).toEqual(["shop"]);
    opened(s, "shop", 2);
    expect(state(s, "shop").kind).toBe("loading");
    s.h.handle({ Schema: { session: 2, result: { Err: "boom" } } });
    expect(state(s, "shop")).toEqual({ kind: "failed", error: "boom" });
    s.h.handle({ Schema: { session: 2, result: { Ok: tree(["sales", [users("orders")]]) } } });
    expect(node(s, "shop").session).toBe(2);
    expect(node(s, "shop").schemas[0]!.name).toBe("sales");
  });

  it("reads every database of a shared engine from one session", () => {
    const s = ready("mysql");
    expect(state(s, "shop").kind).toBe("ready");
    expect(state(s, "empty").kind).toBe("ready");
    expect(node(s, "shop").schemas[0]!.tables[0]!.name).toBe("orders");
    expect(node(s, "empty").schemas).toEqual([]);
    s.h.layout.toggle("all_databases");
    expect(state(s, "sys").kind).toBe("closed");
  });

  it("reloads every session after DDL on a shared engine", () => {
    const s = ready("mysql");
    s.h.w.switchDatabase(s.tab, "shop");
    opened(s, "shop", 2);
    text(s, s.tab, "CREATE TABLE t (id int)");
    s.h.take();
    s.h.w.run(s.tab);
    s.h.take();
    s.h.handle({ QueryFinished: { tab: s.tab, result: { Ok: result() } } });
    expect(named(s.h.take(), "LoadSchema")).toHaveLength(2);
  });

  it("chooses databases on isolated engines", () => {
    const s = ready("postgres");
    s.h.layout.openInstances(s.id);
    expect(s.h.layout.visibleRows().map((d) => [d.name, d.counted])).toEqual([
      ["app", true],
      ["empty", false],
      ["shop", false],
    ]);
    s.h.layout.toggleDatabase("empty");
    s.h.layout.saveVisibility();
    expect(nodeNames(s)).toEqual(["app", "shop"]);
  });

  it("shows everything for a choice of schema names saved by older versions", () => {
    const s = ready("postgres");
    s.h.handle({ Visibility: { connection: s.id, result: { Ok: ["public", "audit"] } } });
    expect(nodeNames(s)).toEqual(["app", "empty", "shop"]);
    s.h.layout.openInstances(s.id);
    expect(s.h.layout.instances?.checked.size).toBe(3);
  });

  it("drops an outdated choice in a dialog opened before the list arrived", () => {
    const s = server("postgres", "app");
    s.h.handle({ Visibility: { connection: s.id, result: { Ok: ["public"] } } });
    s.h.layout.openInstances(s.id);
    s.h.handle({ Databases: { session: 1, result: { Ok: list("app") } } });
    expect(s.h.layout.instances?.checked.size).toBe(3);
    s.h.layout.toggleDatabase("shop");
    s.h.handle({ Databases: { session: 1, result: { Ok: list("app") } } });
    expect(s.h.layout.instances?.checked.size).toBe(2);
  });

  it("ticks everything in a dialog that was open before the list arrived", () => {
    const s = server("postgres", "app");
    s.h.layout.openInstances(s.id);
    expect(s.h.layout.instances?.checked.size).toBe(0);
    s.h.handle({ Databases: { session: 1, result: { Ok: list("app") } } });
    expect(s.h.layout.instances?.checked.size).toBe(3);
    // Once the list is there, unticking everything stays.
    for (const name of ["app", "empty", "shop"]) s.h.layout.toggleDatabase(name);
    s.h.handle({ Databases: { session: 1, result: { Ok: list("app") } } });
    expect(s.h.layout.instances?.checked.size).toBe(0);
  });

  it("hides everything for an explicitly empty choice", () => {
    const s = ready("postgres");
    s.h.layout.toggle("all_databases");
    s.h.handle({ Visibility: { connection: s.id, result: { Ok: [] } } });
    expect(nodeNames(s)).toEqual([]);
  });
});

// ---- stored tabs ----------------------------------------------------------------------------

const savedTab = (title: string, sql: string, database: string | null): SavedTab => ({
  title,
  text: sql,
  database,
  saved: null,
});

const restore = (s: Server, tabs: SavedTab[]) =>
  s.h.handle({ Tabs: { connection: s.id, result: { Ok: tabs } } });

const saves = (c: Command[]) => named(c, "SaveTabs").map((x) => x.tabs);

describe("stored tabs", () => {
  it("replace the blank one and open their database only when used", () => {
    const s = ready("postgres");
    restore(s, [savedTab("one", "select 1", "app"), savedTab("two", "select 2", "shop")]);
    expect(s.h.w.tabs.map((t) => t.title)).toEqual(["one", "two"]);
    const [one, two] = s.h.w.tabs.map((t) => t.id) as [number, number];
    expect(s.h.w.selected).toBe(one);
    expect(opens(s.h.take())).toEqual([]);
    s.h.w.select(two);
    expect(opens(s.h.take())).toEqual(["shop"]);
    s.h.w.run(two);
    expect(executes(s.h.take())).toEqual([]);
    opened(s, "shop", 2);
    expect(tab(s, two).session).toBe(2);
  });

  it("keep a database that fails, and Run retries it", () => {
    const s = ready("postgres");
    restore(s, [savedTab("two", "drop table x", "gone")]);
    const id = s.h.w.selected!;
    s.h.handle({
      DatabaseOpened: { connection: s.id, database: "gone", result: { Err: "does not exist" } },
    });
    expect(tab(s, id)).toMatchObject({ database: "gone", session: null });
    s.h.take();
    s.h.w.run(id);
    const commands = s.h.take();
    expect(opens(commands)).toEqual(["gone"]);
    expect(executes(commands)).toEqual([]);
  });

  it("wait to learn the first session's database", () => {
    const s = server("postgres", null);
    restore(s, [savedTab("one", "select 1", "app")]);
    expect(opens(s.h.take())).toEqual([]);
    s.h.handle({ Databases: { session: 1, result: { Ok: list("app") } } });
    expect(opens(s.h.take())).toEqual([]);
    expect(s.h.w.tabs[0]!.session).toBe(1);
  });

  it("leave a blank tab that was typed in", () => {
    const s = ready("postgres");
    text(s, s.tab, "typed early");
    restore(s, [savedTab("one", "select 1", "app")]);
    expect(s.h.w.tabs).toHaveLength(2);
    expect(s.h.w.selected).toBe(s.tab);
  });

  it("are saved when they change, at most every two seconds", () => {
    const s = ready("postgres");
    const at = (ms: number) => {
      s.h.w.saveChangedTabs(1000 + ms);
      return saves(s.h.take());
    };
    text(s, s.tab, "select 1");
    expect(at(0)).toEqual([]);
    restore(s, []);
    const first = at(10);
    expect(first).toEqual([[{ title: "main #1", text: "select 1", database: "app", saved: null }]]);
    expect(at(5000)).toEqual([]);
    text(s, s.tab, "select 2");
    expect(at(5010)).toHaveLength(1);
    text(s, s.tab, "select 3");
    expect(at(6000)).toEqual([]);
    expect(s.h.w.tabsSaveIn(7000)).toBe(1010);
    expect(at(7010)).toHaveLength(1);
    expect(s.h.w.tabsSaveIn(8010)).toBeNull();
    s.h.w.newTab(1);
    expect(at(20_000)).toEqual([]);
  });

  it("are never overwritten after they failed to load", () => {
    const s = ready("postgres");
    s.h.handle({ Tabs: { connection: s.id, result: { Err: "locked" } } });
    text(s, s.tab, "select 1");
    s.h.w.saveChangedTabs(1);
    expect(saves(s.h.take())).toEqual([]);
    s.h.w.disconnect(1);
    expect(saves(s.h.take())).toEqual([]);
  });

  it("are saved on disconnect, never as the emptied list", () => {
    const s = ready("postgres");
    restore(s, [savedTab("one", "select 1", "app")]);
    text(s, s.h.w.selected!, "select 2");
    s.h.w.disconnect(1);
    const saved = saves(s.h.take());
    expect(saved).toHaveLength(1);
    expect(saved[0]![0]!.text).toBe("select 2");
    s.h.handle({ Disconnected: 1 });
    expect(s.h.w.tabs).toHaveLength(0);
    s.h.w.saveChangedTabs(Date.now() + 60_000);
    expect(saves(s.h.take())).toEqual([]);
  });

  it("show Windows line ends as the editor holds them", () => {
    const { h, id } = connected();
    h.handle({
      Tabs: { connection: id, result: { Ok: [savedTab("a", "select 1\r\nfrom t", null)] } },
    });
    expect(h.w.selectedTab()?.text).toBe("select 1\nfrom t");
  });
});
