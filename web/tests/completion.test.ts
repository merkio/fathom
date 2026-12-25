// Ported from `presenter/tests/completion.rs` and the popup tests of `tests/mod.rs`.
import type { Suggestion } from "@protocol";
import { describe, expect, it } from "vitest";
import { SCHEMA_LOADING, shownText } from "@/stores/completion";
import { connected, result, schema, withSchema, type Harness } from "./harness";

function typed(h: Harness, tab: number, text: string): number {
  h.w.setText(tab, text);
  return text.length;
}

const textOf = (h: Harness, tab: number) => h.w.tab(tab)!.text;

function pick(h: Harness, tab: number, cursor: number, label: string): Suggestion {
  const found = h.completion.popup(tab, cursor).find((s) => shownText(s) === label);
  if (!found) throw new Error(`no suggestion ${label}`);
  return found;
}

describe("the completion popup", () => {
  it("Enter accepts only what was asked for", () => {
    const { h, tab } = withSchema();
    let at = typed(h, tab, "SELECT * FROM cu");
    expect(h.completion.popup(tab, at).length).toBeGreaterThan(0);
    expect(h.completion.enterAccepts(tab, at)).toBe(false);
    // Moving the highlight asks for it, until the text changes.
    h.completion.moveSelection(tab, 1, h.completion.popup(tab, at).length);
    expect(h.completion.enterAccepts(tab, at)).toBe(true);
    at = typed(h, tab, "SELECT * FROM cus");
    h.completion.popup(tab, at);
    expect(h.completion.enterAccepts(tab, at)).toBe(false);
    // So does Ctrl+Space.
    h.completion.requestPopup(tab, at);
    expect(h.completion.enterAccepts(tab, at)).toBe(true);
    expect(h.completion.enterAccepts(tab, at - 1)).toBe(false);
  });

  it("stays away right after a completed word unless requested", () => {
    const { h, tab } = withSchema();
    for (const sql of [
      "SELECT * FROM customers",
      "select",
      "SELECT * FROM customers WHERE email",
      "SELECT count",
      "SELECT * FROM customers ",
      "SELECT 1",
      "SELECT 'cu",
      "-- cu",
    ]) {
      const at = typed(h, tab, sql);
      expect(h.completion.popup(tab, at), sql).toEqual([]);
    }
    const at = typed(h, tab, "SELECT * FROM customers");
    h.completion.requestPopup(tab, at);
    expect(h.completion.popup(tab, at).length).toBeGreaterThan(0);
  });

  it("expands * only on request", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "SELECT * FROM customers");
    const expansion = (s: Suggestion) => s.kind === "Expand";
    expect(h.completion.popup(tab, 8).some(expansion)).toBe(false);
    h.completion.requestPopup(tab, 8);
    h.completion.accept(tab, h.completion.popup(tab, 8).find(expansion)!);
    expect(textOf(h, tab)).toBe("SELECT email FROM customers");
  });

  it("shows while typing and hides after Esc until something changes", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "SELECT * FROM cu");
    expect(h.completion.popup(tab, 16)).toHaveLength(1);
    h.completion.dismiss(tab, 16);
    expect(h.completion.popup(tab, 16)).toEqual([]);
    expect(h.completion.popup(tab, 15)).toHaveLength(1);
    typed(h, tab, "SELECT * FROM cuz");
    expect(h.completion.popup(tab, 17)).toEqual([]);
  });

  it("needs a typed prefix unless requested", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "SELECT * FROM ");
    expect(h.completion.popup(tab, 14)).toEqual([]);
    h.completion.requestPopup(tab, 14);
    expect(h.completion.popup(tab, 14)).toHaveLength(1);
    expect(h.completion.popup(tab, 13)).toEqual([]);
  });

  it("opens after a dot and hides for an exact single match", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "SELECT customers. FROM customers");
    expect(h.completion.popup(tab, 17)).toHaveLength(1);
    typed(h, tab, "SELECT * FROM customers");
    expect(h.completion.popup(tab, 23)).toEqual([]);
  });

  it("wraps the selection, resets it on change and keeps it in range", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "SELECT  FROM customers");
    h.completion.requestPopup(tab, 7);
    const n = h.completion.popup(tab, 7).length;
    expect(n).toBeGreaterThanOrEqual(2);
    h.completion.moveSelection(tab, -1, n);
    expect(h.w.tab(tab)!.completion.selected).toBe(n - 1);
    h.completion.moveSelection(tab, 1, n);
    expect(h.w.tab(tab)!.completion.selected).toBe(0);
    h.completion.moveSelection(tab, 1, n);
    h.w.setText(tab, textOf(h, tab) + " ");
    h.completion.popup(tab, 7);
    expect(h.w.tab(tab)!.completion.selected).toBe(0);
    h.completion.moveSelection(tab, 1, 0); // empty list: nothing happens
  });

  it("rejects a suggestion whose range does not fit the text", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "\u{1F600}");
    const bad = {
      range: { start: 1, end: 2 },
      text: "x",
      kind: "Keyword",
      source: "Local",
      detail: null,
      label: null,
      matches: [],
      doc: null,
      placeholders: [],
      exact: false,
    } satisfies Suggestion;
    expect(h.completion.accept(tab, bad)).toBeNull();
    expect(textOf(h, tab)).toBe("\u{1F600}");
  });

  it("replaces the prefix and returns the cursor", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "SELECT * FROM cu WHERE 1=1");
    const cursor = h.completion.accept(tab, h.completion.suggestions(tab, 16)[0]!);
    expect(textOf(h, tab)).toBe("SELECT * FROM customers c WHERE 1=1");
    expect(cursor).toBe("SELECT * FROM customers c".length);
  });

  it("does not reopen for an accepted word", () => {
    const { h, tab } = withSchema();
    let at = typed(h, tab, "SELECT * FROM cu");
    at = h.completion.accept(tab, h.completion.popup(tab, at)[0]!)!;
    expect(textOf(h, tab)).toBe("SELECT * FROM customers c");
    expect(h.completion.popup(tab, at)).toEqual([]);
    // A schema name ends in a dot: there is more to choose, so the popup stays.
    at = typed(h, tab, "SELECT * FROM pub");
    const dot: Suggestion = {
      range: { start: 14, end: at },
      text: "public.",
      kind: "Schema",
      source: "Local",
      detail: null,
      label: null,
      matches: [],
      doc: null,
      placeholders: [],
      exact: false,
    };
    at = h.completion.accept(tab, dot)!;
    expect(h.completion.popup(tab, at).length).toBeGreaterThan(0);
  });

  it("offers nothing when the schema failed", () => {
    const { h, session, tab } = connected();
    h.handle({ Schema: { session, result: { Err: "denied" } } });
    typed(h, tab, "SELECT * FROM ");
    expect(h.completion.suggestions(tab, 14)).toEqual([]);
  });

  it("shows the loading hint with what needs no schema", () => {
    const first = connected();
    const at = typed(first.h, first.tab, "sel");
    expect(first.h.completion.popup(first.tab, at).some((s) => s.text === "select")).toBe(true);
    expect(first.h.completion.popupHint(first.tab, at)).toBe(SCHEMA_LOADING);
    expect(first.h.completion.popupHint(first.tab, 0)).toBeNull();
    const second = withSchema();
    const there = typed(second.h, second.tab, "sel");
    expect(second.h.completion.popupHint(second.tab, there)).toBeNull();
  });

  it("follows the table alias setting", () => {
    const { h, tab } = withSchema();
    const at = typed(h, tab, "SELECT * FROM cu");
    expect(h.completion.popup(tab, at)[0]!.text).toBe("customers c");
    h.layout.toggle("table_aliases");
    expect(h.completion.popup(tab, at)[0]!.text).toBe("customers");
  });
});

describe("snippets", () => {
  it("are filled in stop by stop", () => {
    const { h, tab } = withSchema();
    const at = typed(h, tab, "sel");
    const cursor = h.completion.accept(tab, pick(h, tab, at, "sel"));
    expect(textOf(h, tab)).toBe("select * from table_name");
    const first = h.completion.placeholder(tab)!;
    expect(textOf(h, tab).slice(first.start, first.end)).toBe("table_name");
    expect(cursor).toBe(first.end);

    // Typing replaces the selection; the later stops follow.
    typed(h, tab, "select * from cust");
    h.completion.syncPlaceholders(tab, 18);
    expect(h.completion.placeholder(tab)).toEqual({ start: 14, end: 18 });
    // Accepting a completion inside a stop keeps the snippet going.
    h.completion.accept(tab, pick(h, tab, 18, "customers c"));
    expect(textOf(h, tab)).toBe("select * from customers c");
    expect(h.completion.placeholder(tab)).toEqual({ start: 14, end: 25 });

    const next = h.completion.nextPlaceholder(tab, false)!;
    expect(textOf(h, tab).slice(next.start, next.end)).toBe("*");
    expect(h.completion.nextPlaceholder(tab, true)).toEqual({ start: 14, end: 25 });
    h.completion.nextPlaceholder(tab, false);
    // The last Tab goes to the end and leaves the snippet.
    expect(h.completion.nextPlaceholder(tab, false)).toEqual({ start: 25, end: 25 });
    expect(h.completion.placeholder(tab)).toBeNull();
    expect(h.completion.nextPlaceholder(tab, false)).toBeNull();
  });

  it.each(["cursor", "edit", "escape"])("end when the placeholders are left (%s)", (leave) => {
    const { h, tab } = withSchema();
    const at = typed(h, tab, "sel");
    h.completion.accept(tab, pick(h, tab, at, "sel"));
    expect(h.completion.placeholders(tab).length).toBeGreaterThan(0);
    if (leave === "cursor") h.completion.syncPlaceholders(tab, 0);
    else if (leave === "edit") {
      typed(h, tab, "SELECT * from table_name");
      h.completion.syncPlaceholders(tab, 6);
    } else h.completion.cancelPlaceholders(tab);
    expect(h.completion.placeholder(tab)).toBeNull();
  });

  it("keep the popup away from Tab while a placeholder is untouched", () => {
    const { h, tab } = withSchema();
    const at = typed(h, tab, "cte");
    const cursor = h.completion.accept(tab, pick(h, tab, at, "cte"))!;
    expect(h.completion.popup(tab, cursor)).toEqual([]);
    h.completion.requestPopup(tab, cursor);
    h.completion.popup(tab, cursor);
  });
});

describe("underlines and signature help", () => {
  it("report unknown names unless switched off or loading", () => {
    const { h, session, tab } = withSchema();
    typed(h, tab, "SELECT emial FROM customers");
    const found = h.completion.diagnostics(tab, 0);
    expect(found).toHaveLength(1);
    expect(found[0]!.kind).toBe("UnknownColumn");
    expect(found[0]!.suggestions).toEqual(["email"]);

    h.layout.toggle("diagnostics");
    const saved = h.take()[0] as { SaveUiPrefs: { diagnostics: boolean } };
    expect(saved.SaveUiPrefs.diagnostics).toBe(false);
    expect(h.completion.diagnostics(tab, 0)).toEqual([]);
    h.layout.toggle("diagnostics");
    expect(h.completion.diagnostics(tab, 0)).toHaveLength(1);

    // A reload: the schema may be out of date, so nothing is said.
    h.w.refreshSchema(session);
    expect(h.completion.diagnostics(tab, 0)).toEqual([]);
  });

  it("do not report temporary tables made in the session", () => {
    const { h, tab } = withSchema();
    typed(h, tab, "CREATE TEMPORARY TABLE scratch (x int)");
    h.w.run(tab);
    h.handle({ QueryFinished: { tab, result: { Ok: result() } } });
    h.handle({ Schema: { session: 1, result: { Ok: schema() } } });
    typed(h, tab, "SELECT * FROM scratch");
    expect(h.completion.diagnostics(tab, 0)).toEqual([]);
    typed(h, tab, "SELECT * FROM other");
    expect(h.completion.diagnostics(tab, 0)).toHaveLength(1);
  });

  it("signature help follows the cursor and Esc hides it", () => {
    const { h, tab } = withSchema();
    const at = typed(h, tab, "SELECT max(");
    expect(h.completion.signatureHelp(tab, at)).not.toBeNull();
    h.completion.dismiss(tab, at);
    expect(h.completion.signatureHelp(tab, at)).toBeNull();
  });
});
