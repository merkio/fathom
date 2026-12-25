// Ported from `ui/client-core/src/presenter/tests/mod.rs`: tabs, running, history, the form.
import { describe, expect, it } from "vitest";
import { useLayout } from "@/stores/layout";
import { connected, named, names, profile, result, schema, setup, withSchema } from "./harness";

describe("connecting and running", () => {
  it("opens a tab and loads the schema", () => {
    const h = setup();
    const of = profile();
    h.handle({ Connections: { Ok: [of] } });
    h.connections.connect(of.id);
    h.connections.connect(of.id); // double click while connecting is ignored
    expect(h.take()).toEqual([{ Connect: of.id }]);

    h.handle({ Connected: { connection: of.id, result: { Ok: 7 } } });
    expect(h.connections.connecting.size).toBe(0);
    expect(h.w.open).toHaveLength(1);
    expect(h.w.tabs).toHaveLength(1);
    expect(h.w.selectedTab()?.title).toBe("main #1");
    const commands = h.take();
    expect(commands[0]).toEqual({ LoadSchema: 7 });
    expect(commands[1]).toEqual({ LoadHistory: of.id });
  });

  it("reports a failed connect and allows a retry", () => {
    const h = setup();
    h.connections.connect("x");
    h.handle({ Connected: { connection: "x", result: { Err: "refused" } } });
    expect(h.server.status).toEqual({ kind: "error", text: "refused" });
    h.take();
    h.connections.connect("x");
    expect(h.take()).toHaveLength(1);
  });

  it("sends Execute once and tracks the state", () => {
    const { h, id, session, tab } = connected();
    h.w.run(tab); // empty text: nothing happens
    expect(h.take()).toEqual([]);

    h.w.setText(tab, "select 1");
    h.w.run(tab);
    h.w.run(tab); // already running
    expect(h.take()).toEqual([
      { Execute: { tab, session, connection: id, text: "select 1" } },
    ]);
    expect(h.w.selectedTab()?.state.kind).toBe("running");

    h.handle({ QueryFinished: { tab, result: { Ok: result(2) } } });
    const state = h.w.selectedTab()!.state;
    expect(state.kind === "done" && state.result.rows.length).toBe(2);
    expect(h.take()).toEqual([{ LoadHistory: id }]);
  });

  it("shows a failed query in the tab", () => {
    const { h, tab } = connected();
    h.w.setText(tab, "bad");
    h.w.run(tab);
    h.handle({ QueryFinished: { tab, result: { Err: "syntax error" } } });
    expect(h.w.selectedTab()?.state).toEqual({ kind: "failed", error: "syntax error" });
  });

  it("cancels only while running", () => {
    const { h, session, tab } = connected();
    h.w.cancel(tab);
    expect(h.take()).toEqual([]);
    h.w.setText(tab, "select pg_sleep(60)");
    h.w.run(tab);
    h.take();
    h.w.cancel(tab);
    expect(h.take()).toEqual([{ Cancel: { session, tab } }]);
  });

  it("cancels a running tab that is closed", () => {
    const { h, session, tab } = connected();
    h.w.setText(tab, "select 1");
    h.w.run(tab);
    h.take();
    h.w.closeTab(tab);
    expect(h.w.tabs).toHaveLength(0);
    expect(h.w.selected).toBeNull();
    expect(h.take()).toEqual([{ Cancel: { session, tab } }]);
  });

  it("removes the session and its tabs on disconnect, without cancelling", () => {
    const { h, session } = connected();
    h.w.newTab(session);
    h.take();
    h.handle({ Disconnected: session });
    expect(h.w.open).toHaveLength(0);
    expect(h.w.tabs).toHaveLength(0);
    expect(h.w.selected).toBeNull();
    expect(names(h.take())).not.toContain("Cancel");
  });

  it("applies history only to the selected tab's connection", () => {
    const { h, id } = connected();
    const entry = (text: string) => ({
      connection_id: id,
      text,
      executed_at: { secs_since_epoch: 0, nanos_since_epoch: 0 },
      elapsed: { secs: 0, nanos: 0 },
      succeeded: true,
    });
    h.handle({ History: { connection: "other", result: { Ok: [entry("other")] } } });
    expect(h.w.history).toHaveLength(0);
    h.handle({ History: { connection: id, result: { Ok: [entry("select 42")] } } });
    h.w.useHistory(0);
    expect(h.w.selectedTab()?.text).toBe("select 42");
  });

  it("reloads the history when another tab is selected", () => {
    const { h, id, session, tab: first } = connected();
    const second = h.w.newTab(session)!;
    h.take();
    h.w.select(first);
    expect(h.take()).toEqual([{ LoadHistory: id }]);
    h.w.select(first); // no change, no command
    expect(h.take()).toEqual([]);
    h.w.select(second);
    expect(h.take()).toHaveLength(1);
  });

  it("follows the connection's driver for its dialect", () => {
    const { h, tab } = connected();
    expect(h.w.dialectOf(h.w.tab(tab)!.connection).kind).toBe("postgres");
    expect(h.server.driverKinds).toEqual(["postgres"]);
  });
});

describe("the connection form", () => {
  it("sends the profile and password once", () => {
    const h = setup();
    h.connections.newConnection();
    h.connections.form!.name = "db";
    h.connections.form!.password = "pw";
    h.connections.saveForm();
    const [sent] = named(h.take(), "SaveConnection");
    expect(sent?.password).toBe("pw");
    expect(h.connections.form?.password).toBe("");

    h.handle({ Saved: { Ok: profile() } });
    expect(h.connections.form).toBeNull();
    expect(h.take()).toEqual(["LoadConnections"]);
  });

  it("sends nothing for an invalid form", () => {
    const h = setup();
    h.connections.newConnection();
    h.connections.form!.port = "abc";
    h.connections.saveForm();
    expect(h.take()).toEqual([]);
    expect(h.server.status?.kind).toBe("error");
  });

  it("keeps the typed password while testing", () => {
    const h = setup();
    h.connections.newConnection();
    h.connections.form!.password = "pw";
    h.connections.testForm();
    expect(h.connections.testing).toBe(true);
    expect(named(h.take(), "TestConnection")[0]?.password).toBe("pw");
    expect(h.connections.form?.password).toBe("pw");
    h.handle({ TestFinished: { Err: "bad password" } });
    expect(h.connections.testing).toBe(false);
    expect(h.server.status).toEqual({ kind: "error", text: "bad password" });
  });

  it("neither edits, deletes nor gives a default to a declared connection", () => {
    const h = setup();
    const declared = profile();
    declared.options.declared = "true";
    h.handle({ Connections: { Ok: [declared] } });
    h.take();
    h.connections.edit(declared.id);
    h.connections.requestDelete(declared.id);
    h.connections.confirmDelete();
    expect(h.connections.form).toBeNull();
    expect(h.take()).toEqual([]);
  });

  it("keeps and shows the problems of declared connections", () => {
    const h = setup();
    h.handle({ ConnectionProblems: ["`a`: broken"] });
    expect(h.connections.problems).toEqual(["`a`: broken"]);
    expect(h.server.status).toEqual({ kind: "error", text: "`a`: broken" });
  });

  it("says when typed passwords will not last", () => {
    const h = setup();
    expect(h.server.secretsNote).toBeNull();
    h.server.welcome = {
      ...h.server.welcome!,
      host: { hosted: true, secrets_persist: false, storage_kinds: [] },
    };
    expect(h.server.secretsNote).toContain("memory only");
  });

  it("connects and chooses databases once the new connection is up", () => {
    const h = setup();
    h.connections.newConnection();
    Object.assign(h.connections.form!, { name: "Reporting", username: "analyst" });
    h.connections.saveFormAndChoose();
    const saved = named(h.take(), "SaveConnection")[0]!.profile;
    h.handle({ Saved: { Ok: saved } });
    h.handle({ Connections: { Ok: [saved] } });
    expect(named(h.take(), "Connect")).toEqual([saved.id]);
    expect(useLayout().instances).toBeNull();
    h.handle({ Connected: { connection: saved.id, result: { Ok: 7 } } });
    expect(useLayout().instances?.selected).toBe(saved.id);
  });

  it("does not arm connect-and-choose for an invalid form", () => {
    const h = setup();
    h.connections.newConnection();
    h.connections.form!.port = "not a port";
    h.connections.saveFormAndChoose();
    expect(h.take()).toEqual([]);
    h.handle({ Saved: { Ok: profile() } });
    expect(names(h.take())).not.toContain("Connect");
  });
});

describe("the schema after a statement", () => {
  it("is reloaded after DDL but not after selects", () => {
    const { h, session, tab } = withSchema();
    for (const [sql, refreshes] of [
      ["select 1", false],
      ["CREATE TABLE t (id int)", true],
    ] as const) {
      h.w.setText(tab, sql);
      h.w.run(tab);
      h.take();
      h.handle({ QueryFinished: { tab, result: { Ok: result() } } });
      expect(named(h.take(), "LoadSchema").includes(session), sql).toBe(refreshes);
    }
    expect(h.w.open[0]!.schema.kind).toBe("loading");
  });

  it("is not reloaded after failed DDL", () => {
    const { h, tab } = withSchema();
    h.w.setText(tab, "DROP TABLE nope");
    h.w.run(tab);
    h.take();
    h.handle({ QueryFinished: { tab, result: { Err: "no such table" } } });
    expect(names(h.take())).not.toContain("LoadSchema");
  });

  it("is judged by what ran, not by what the editor holds now", () => {
    const { h, tab } = withSchema();
    h.w.setText(tab, "DROP TABLE t");
    h.w.run(tab);
    h.take();
    h.w.setText(tab, "select 1");
    h.handle({ QueryFinished: { tab, result: { Ok: result() } } });
    expect(names(h.take())).toContain("LoadSchema");
  });

  it("is reloaded after the search path changed", () => {
    const { h, session, tab } = withSchema();
    h.w.setText(tab, "SET search_path TO audit");
    h.w.run(tab);
    h.take();
    h.handle({ QueryFinished: { tab, result: { Ok: result() } } });
    expect(named(h.take(), "LoadSchema")).toContain(session);
  });

  it("is loaded into the engine", () => {
    const { h, session, tab } = connected();
    h.w.setText(tab, "SELECT * FROM cu");
    expect(h.completion.suggestions(tab, 16)).toEqual([]);
    h.handle({ Schema: { session, result: { Ok: schema() } } });
    expect(h.completion.suggestions(tab, 16).map((s) => s.text)).toEqual(["customers c"]);
    expect(h.take()).toEqual([]);
  });
});
