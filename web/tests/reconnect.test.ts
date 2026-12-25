// What the web UI alone needs: coming back after the connection to the server was lost,
// without running anything.
import type { Command, Welcome } from "@protocol";
import { describe, expect, it } from "vitest";
import { onLinkState } from "@/stores/events";
import {
  customersResult,
  dialect,
  edit,
  keyedSchema,
  named,
  names,
  profile,
  setup,
  type Harness,
} from "./harness";

const lose = () =>
  onLinkState({ kind: "waiting", reason: "gone", retryInMs: 500, wasReady: true });
const back = (welcome: Welcome) => onLinkState({ kind: "ready", welcome });

function twoDatabases() {
  const h = setup([dialect("postgres", "Isolated")]);
  const of = profile();
  of.database = "app";
  h.handle({ Connections: { Ok: [of] } });
  h.connections.connect(of.id);
  h.handle({ Connected: { connection: of.id, result: { Ok: 1 } } });
  const databases = {
    current: "app",
    databases: [
      { name: "app", accessible: true, system: false },
      { name: "shop", accessible: true, system: false },
    ],
  };
  h.handle({ Databases: { session: 1, result: { Ok: databases } } });
  h.handle({ Schema: { session: 1, result: { Ok: keyedSchema() } } });
  h.handle({ Tabs: { connection: of.id, result: { Ok: [] } } });
  const first = h.w.selected!;
  h.w.setText(first, "SELECT * FROM public.customers");
  h.w.run(first);
  h.handle({ QueryFinished: { tab: first, result: { Ok: customersResult() } } });
  edit(h, first, 0, 2, "Pro");
  const second = h.w.newTab(1)!;
  h.w.switchDatabase(second, "shop");
  h.handle({ DatabaseOpened: { connection: of.id, database: "shop", result: { Ok: 2 } } });
  h.w.setText(second, "select pg_sleep(60)");
  h.w.run(second);
  h.take();
  return { h, id: of.id, first, second, databases, welcome: h.server.welcome! };
}

const running = (commands: Command[]) => named(commands, "Execute");

function reconnect(h: Harness, id: string, session: number) {
  h.handle({ Connected: { connection: id, result: { Ok: session } } });
}

describe("a lost connection", () => {
  it("keeps tabs, results and staged edits, and says what is uncertain", () => {
    const { h, first, second } = twoDatabases();
    lose();
    expect(h.w.open).toEqual([]);
    expect(h.w.tabs).toHaveLength(2);
    expect(h.w.tab(first)!.state.kind).toBe("done");
    expect(h.w.tab(first)!.grid.edits.size).toBe(1);
    expect(h.w.tab(second)!.state).toMatchObject({ kind: "failed" });
    expect(h.w.tabs.every((t) => t.session === null)).toBe(true);
    h.w.run(first);
    expect(h.take()).toEqual([]);
    // Nor can a tab be moved to a database that cannot be opened.
    h.w.switchDatabase(first, "shop");
    expect(h.w.tab(first)).toMatchObject({ database: "app", switching: null });
  });

  it("reconnects and reopens what was open without running anything", () => {
    const { h, id, first, second, databases, welcome } = twoDatabases();
    lose();
    h.take();
    back(welcome);
    const hello = h.take();
    expect(named(hello, "Connect")).toEqual([id]);
    expect(names(hello)).toContain("LoadConnections");
    reconnect(h, id, 11);
    const connected = h.take();
    expect(names(connected)).not.toContain("LoadTabs");
    expect(h.w.tabs).toHaveLength(2);
    expect(h.w.tab(first)!.session).toBe(11);
    h.handle({ Databases: { session: 11, result: { Ok: databases } } });
    expect(named(h.take(), "OpenDatabase").map((o) => o.database)).toEqual(["shop"]);
    h.handle({ DatabaseOpened: { connection: id, database: "shop", result: { Ok: 12 } } });
    expect(h.w.tab(second)!.session).toBe(12);
    expect(h.w.tab(first)!.grid.edits.size).toBe(1);
    expect(running(h.take())).toEqual([]);
    // What the server holds is uncertain, so the tabs are written again.
    h.handle({ Schema: { session: 11, result: { Ok: keyedSchema() } } });
    h.w.saveChangedTabs(Date.now() + 10_000);
    expect(named(h.take(), "SaveTabs")[0]?.tabs).toHaveLength(2);
  });

  it("keeps the tabs when connecting fails, for the next try", () => {
    const { h, id, welcome } = twoDatabases();
    lose();
    back(welcome);
    h.handle({ Connected: { connection: id, result: { Err: "password required" } } });
    expect(h.w.tabs).toHaveLength(2);
    h.take();
    h.connections.connect(id);
    reconnect(h, id, 11);
    expect(h.w.tabs).toHaveLength(2);
    expect(names(h.take())).not.toContain("LoadTabs");
  });

  it("closes the tabs of a connection that no longer exists", () => {
    const { h, id, welcome } = twoDatabases();
    lose();
    back(welcome);
    h.handle({ Connected: { connection: id, result: { Err: "unknown connection" } } });
    h.handle({ Connections: { Ok: [] } });
    expect(h.w.tabs).toHaveLength(0);
  });

  it("does not claim an apply that was under way", () => {
    const { h, first } = twoDatabases();
    h.grid.apply(first);
    expect(h.w.tab(first)!.grid.applying).toBe(true);
    lose();
    expect(h.w.tab(first)!.grid.applying).toBe(false);
    expect(h.w.tab(first)!.grid.edits.size).toBe(1);
    expect(h.server.status?.text).toContain("Refresh to see");
  });
});
