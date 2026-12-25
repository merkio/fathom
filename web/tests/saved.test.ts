// Ported from `presenter/tests/saved.rs`.
import type { SavedQuery } from "@protocol";
import { describe, expect, it } from "vitest";
import { connected, named, names, setup } from "./harness";

const query = (name: string, text: string, connection: string | null = null): SavedQuery => ({
  id: crypto.randomUUID(),
  name,
  text,
  connection,
  updated_at: { secs_since_epoch: 0, nanos_since_epoch: 0 },
});

function withText(sql: string) {
  const c = connected();
  c.h.w.setText(c.tab, sql);
  return c;
}

const sentSave = (commands: ReturnType<ReturnType<typeof setup>["take"]>) =>
  named(commands, "SaveQuery")[0]?.draft;

describe("saved queries", () => {
  it("ask for a name before saving an unnamed query", () => {
    const { h } = withText("select 1");
    h.saved.saveCurrent();
    expect(h.saved.dialog?.name).toBe("");
    h.saved.confirmSave();
    expect(h.take()).toEqual([]);
    expect(h.server.status?.text).toContain("name");
    h.saved.dialog!.name = "  customers  ";
    h.saved.confirmSave();
    expect(sentSave(h.take())).toMatchObject({ id: null, name: "  customers  ", text: "select 1" });
  });

  it("refuse to save nothing", () => {
    const { h } = withText("  ");
    h.saved.saveCurrent();
    expect(h.saved.dialog).toBeNull();
    expect(h.server.status?.text).toContain("no SQL");
  });

  it("link and name the tab, and close the dialog, on success", () => {
    const { h, tab } = withText("select 1");
    h.saved.saveCurrent();
    h.saved.dialog!.name = "customers";
    h.saved.confirmSave();
    const q = query("customers", "select 1");
    h.handle({ QuerySaved: { tab, result: { Ok: q } } });
    expect(h.saved.dialog).toBeNull();
    expect(h.saved.list).toEqual([q]);
    expect(h.w.tab(tab)).toMatchObject({ saved: q.id, title: "customers" });
    expect(h.saved.isDirty(tab)).toBe(false);
    expect(h.server.status?.text).toContain("customers");
  });

  it("keep the dialog open after a failed save", () => {
    const { h, tab } = withText("select 1");
    h.saved.saveCurrent();
    h.saved.dialog!.name = "taken";
    h.handle({
      QuerySaved: { tab, result: { Err: "A saved query named `taken` already exists." } },
    });
    expect(h.saved.dialog).not.toBeNull();
    expect(h.server.status?.text).toContain("already exists");
  });

  it("update a linked tab in place and mark unsaved edits", () => {
    const { h, tab } = withText("select 1");
    const q = query("report", "select 1");
    h.handle({ SavedQueries: { Ok: [q] } });
    h.saved.openSaved(q.id);
    const linked = h.w.selected!;
    expect(linked).not.toBe(tab);
    expect(h.w.tab(linked)!.text).toBe("select 1");
    expect(h.saved.isDirty(linked)).toBe(false);
    h.w.setText(linked, "select 2");
    expect(h.saved.isDirty(linked)).toBe(true);
    h.take();
    h.saved.saveCurrent();
    expect(h.saved.dialog).toBeNull();
    expect(sentSave(h.take())).toMatchObject({ id: q.id, name: "report", text: "select 2" });
  });

  it("make a new copy with Save as", () => {
    const { h } = withText("select 1");
    const q = query("report", "select 1");
    h.handle({ SavedQueries: { Ok: [q] } });
    h.saved.openSaved(q.id);
    h.saved.openDialog(true);
    expect(h.saved.dialog?.name).toBe("report");
    h.saved.dialog!.name = "report copy";
    h.take();
    h.saved.confirmSave();
    expect(sentSave(h.take())).toMatchObject({ id: null, name: "report copy" });
  });

  it("open on their own connection, once, and never run", () => {
    const { h, id, session, tab } = connected();
    const q = query("report", "select 1", id);
    h.handle({ SavedQueries: { Ok: [q] } });
    h.take();
    h.saved.openSaved(q.id);
    const opened = h.w.selected!;
    expect(opened).not.toBe(tab);
    expect(h.w.tab(opened)!.session).toBe(session);
    expect(names(h.take())).not.toContain("Execute");
    h.w.select(tab);
    h.saved.openSaved(q.id);
    expect(h.w.selected).toBe(opened);
    expect(h.w.tabs).toHaveLength(2);
  });

  it("explain what to do without a connection", () => {
    const h = setup();
    const q = query("report", "select 1");
    h.handle({ SavedQueries: { Ok: [q] } });
    h.saved.openSaved(q.id);
    expect(h.w.tabs).toHaveLength(0);
    expect(h.server.status?.text).toContain("Connect");
  });

  it("need a confirmation to be deleted, and leave open tabs unlinked", () => {
    const { h } = withText("select 1");
    const q = query("report", "select 1");
    h.handle({ SavedQueries: { Ok: [q] } });
    h.saved.openSaved(q.id);
    const linked = h.w.selected!;
    h.take();
    h.saved.requestDelete(q.id);
    expect(h.take()).toEqual([]);
    h.saved.cancelDelete();
    h.saved.confirmDeletion();
    expect(h.take()).toEqual([]);
    h.saved.requestDelete(q.id);
    h.saved.confirmDeletion();
    expect(h.take()).toEqual([{ DeleteSavedQuery: q.id }]);
    h.handle({ SavedQueries: { Ok: [] } });
    expect(h.w.tab(linked)).toMatchObject({ saved: null, text: "select 1" });
  });

  it("report a failed load and keep the old list", () => {
    const h = setup();
    const q = query("a", "select 1");
    h.handle({ SavedQueries: { Ok: [q] } });
    h.handle({ SavedQueries: { Err: "disk" } });
    expect(h.saved.list).toEqual([q]);
    expect(h.server.status?.text).toContain("disk");
  });
});
