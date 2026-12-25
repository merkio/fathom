// Ported from `presenter/tests/row_editing.rs` and `grid.rs`.
import { describe, expect, it } from "vitest";
import { NULL_TEXT } from "@/stores/grid";
import { customersResult, edit, gridReady, named, names, result, type Harness } from "./harness";

const grid = (h: Harness, tab: number) => h.w.tab(tab)!.grid;
const applied = (h: Harness, tab: number, inTransaction = false) =>
  h.handle({
    ChangesApplied: {
      tab,
      result: {
        Ok: {
          applied: "1",
          rows_affected: "1",
          atomic: true,
          in_open_transaction: inTransaction,
        },
      },
    },
  });

describe("row editing", () => {
  it("is for plain selects only, never on read-only connections", () => {
    const plain = gridReady();
    expect(plain.h.grid.source(plain.tab)).not.toBeNull();
    const joined = gridReady("SELECT * FROM public.customers a JOIN x ON true");
    expect(joined.h.grid.source(joined.tab)).toBeNull();
    const readOnly = gridReady("SELECT * FROM public.customers", true);
    expect(readOnly.h.grid.source(readOnly.tab)).toBeNull();
  });

  it("sends nothing while staging", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    h.grid.toggleSelected(tab, 1);
    h.grid.stageDeleteSelected(tab);
    h.grid.openReview(tab);
    expect(h.take()).toEqual([]);
  });

  it("does not edit key columns; other cells start from their value", () => {
    const { h, tab } = gridReady();
    h.grid.beginEdit(tab, 0, 0);
    expect(grid(h, tab).editing).toBeNull();
    h.grid.beginEdit(tab, 0, 1);
    expect(grid(h, tab).editing).toEqual({ row: 0, col: 1 });
    expect(grid(h, tab).draft).toBe("Olivia");
    h.grid.cancelEdit(tab);
    h.grid.beginEdit(tab, 1, 2);
    expect(grid(h, tab).draft).toBe(NULL_TEXT);
  });

  it("unstages an edit typed back to the original", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 1, "Olivia C.");
    expect(grid(h, tab).edits.size).toBe(1);
    edit(h, tab, 0, 1, "Olivia");
    expect(grid(h, tab).edits.size).toBe(0);
  });

  it("keys the changes by primary key and carries the column types", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    edit(h, tab, 1, 1, "NULL");
    edit(h, tab, 2, 1, "Emma W.");
    h.grid.toggleSelected(tab, 2);
    h.grid.stageDeleteSelected(tab);
    const changes = h.grid.stagedChanges(tab)!;
    expect(changes.schema).toBe("public");
    expect(changes.table).toBe("customers");
    expect(changes.column_types[0]).toEqual(["id", "integer"]);
    expect(changes.changes).toEqual([
      { Update: { key: [["id", { Int: "1042" }]], set: [["plan", { Text: "Pro" }]] } },
      { Update: { key: [["id", { Int: "1041" }]], set: [["name", "Null"]] } },
      { Delete: { key: [["id", { Int: "1040" }]] } },
    ]);
  });

  it("drops the edits of a deleted row, and takes a deletion back", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 2, 1, "x");
    h.grid.toggleSelected(tab, 2);
    h.grid.stageDeleteSelected(tab);
    expect([grid(h, tab).edits.size, grid(h, tab).deleted.size]).toEqual([0, 1]);
    expect(grid(h, tab).selected.size).toBe(0);
    h.grid.beginEdit(tab, 2, 1);
    expect(grid(h, tab).editing).toBeNull();
    h.grid.unstageDelete(tab, 2);
    expect(grid(h, tab).deleted.size).toBe(0);
  });

  it("applies once, and only when there is something to apply", () => {
    const { h, tab } = gridReady();
    h.grid.apply(tab);
    expect(h.take()).toEqual([]);
    edit(h, tab, 0, 2, "Pro");
    h.grid.apply(tab);
    h.grid.apply(tab); // a double click
    const sent = h.take();
    expect(named(sent, "ApplyChanges")).toHaveLength(1);
    expect(sent).toHaveLength(1);
    expect(grid(h, tab).applying).toBe(true);
  });

  it("reruns the statement that ran after success", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    h.w.setText(tab, "SELECT 'unrelated'");
    h.grid.apply(tab);
    h.take();
    applied(h, tab);
    expect(grid(h, tab).edits.size).toBe(0);
    expect(grid(h, tab).applying).toBe(false);
    expect(h.w.tab(tab)!.state.kind).toBe("running");
    expect(named(h.take(), "Execute")[0]?.text).toBe("SELECT * FROM public.customers");
    expect(h.server.status?.text).toContain("transaction");
  });

  it("announces edits inside an open transaction as not committed", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    h.grid.apply(tab);
    h.take();
    applied(h, tab, true);
    expect(h.server.status?.text).toContain("open transaction");
    expect(h.server.status?.text).toContain("NOT committed");
    expect(names(h.take())).toEqual(["Execute"]);
  });

  it("keeps everything staged after a failure", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    h.grid.apply(tab);
    h.take();
    h.handle({ ChangesApplied: { tab, result: { Err: "a change touched 0 rows" } } });
    expect(grid(h, tab).edits.size).toBe(1);
    expect(grid(h, tab).applying).toBe(false);
    expect(h.server.status?.text).toContain("0 rows");
    expect(h.take()).toEqual([]);
  });

  it("discards what was staged for an older result", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    h.handle({ QueryFinished: { tab, result: { Ok: customersResult() } } });
    expect(grid(h, tab).edits.size).toBe(0);
  });

  it("lists old and new values and deletions in the review", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    edit(h, tab, 1, 2, "Team");
    h.grid.toggleSelected(tab, 2);
    h.grid.stageDeleteSelected(tab);
    const lines = h.grid.reviewLines(tab);
    expect(lines).toHaveLength(3);
    expect(lines[0]).toMatchObject({ kind: "update", row: "1042", columns: [["plan", "Free", "Pro"]] });
    expect(lines[1]!.columns).toEqual([["plan", "NULL", "Team"]]);
    expect(lines[2]).toMatchObject({ kind: "delete", row: "1040", label: "Emma" });
  });

  it("discards everything, review included", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    h.grid.openReview(tab);
    expect(grid(h, tab).reviewOpen).toBe(true);
    h.grid.discard(tab);
    expect(grid(h, tab).reviewOpen).toBe(false);
    h.grid.openReview(tab);
    expect(grid(h, tab).reviewOpen).toBe(false);
  });

  it("takes back one row and closes an empty review", () => {
    const { h, tab } = gridReady();
    edit(h, tab, 0, 2, "Pro");
    h.grid.toggleSelected(tab, 2);
    h.grid.stageDeleteSelected(tab);
    h.grid.openReview(tab);
    expect(h.grid.reviewLines(tab).map((l) => l.index)).toEqual([0, 2]);
    h.grid.unstageRow(tab, 2);
    expect([grid(h, tab).edits.size, grid(h, tab).deleted.size]).toEqual([1, 0]);
    expect(grid(h, tab).reviewOpen).toBe(true);
    h.grid.unstageRow(tab, 0);
    expect(grid(h, tab).reviewOpen).toBe(false);
  });
});

describe("viewing the grid", () => {
  it("filters on any cell and keeps the row indexes", () => {
    const { h, tab } = gridReady();
    expect(h.grid.visibleRows(tab)).toEqual([0, 1, 2]);
    h.grid.setFilter(tab, "  EMMA ");
    expect(h.grid.visibleRows(tab)).toEqual([2]);
    h.grid.setFilter(tab, "pro");
    expect(h.grid.visibleRows(tab)).toEqual([2]);
    h.grid.setFilter(tab, "zzz");
    expect(h.grid.visibleRows(tab)).toEqual([]);
    h.grid.toggleFilter(tab);
    h.grid.toggleFilter(tab);
    expect(h.grid.visibleRows(tab)).toHaveLength(3);
  });

  it("ticks all visible rows and back", () => {
    const { h, tab } = gridReady();
    h.grid.setFilter(tab, "o");
    const visible = h.grid.visibleRows(tab);
    h.grid.toggleSelectAll(tab);
    expect([...grid(h, tab).selected]).toEqual(visible);
    h.grid.toggleSelectAll(tab);
    expect(grid(h, tab).selected.size).toBe(0);
  });

  it("copies a header and the ticked rows, NULL as an empty cell", () => {
    const { h, tab } = gridReady();
    expect(h.grid.copySelectedText(tab)).toBeNull();
    h.grid.toggleSelected(tab, 1);
    h.grid.toggleSelected(tab, 0);
    expect(h.grid.copySelectedText(tab)).toBe(
      "id\tname\tplan\n1042\tOlivia\tFree\n1041\tLiam\t",
    );
  });

  it("keeps a copy rectangular", () => {
    const { h, tab } = gridReady();
    const state = h.w.tab(tab)!.state;
    if (state.kind === "done") state.result.rows[0]![1] = { Text: "a\tb\nc" };
    h.grid.toggleSelected(tab, 0);
    const text = h.grid.copySelectedText(tab)!;
    expect(text.split("\n")).toHaveLength(2);
    expect(text).toContain("a b c");
  });

  it("edits the first non-key cell of the first ticked row", () => {
    const { h, tab } = gridReady();
    h.grid.editSelectedRow(tab);
    expect(grid(h, tab).editing).toBeNull();
    h.grid.toggleSelected(tab, 2);
    h.grid.toggleSelected(tab, 1);
    h.grid.editSelectedRow(tab);
    expect(grid(h, tab).editing).toEqual({ row: 1, col: 1 });
  });

  it("refreshes by running again, never dropping staged edits", () => {
    const { h, tab } = gridReady();
    h.grid.refresh(tab);
    expect(named(h.take(), "Execute")[0]?.text).toBe("SELECT * FROM public.customers");
    h.handle({ QueryFinished: { tab, result: { Ok: customersResult() } } });
    h.take();
    edit(h, tab, 0, 2, "Pro");
    h.grid.refresh(tab);
    expect(h.take()).toEqual([]);
    expect(grid(h, tab).edits.size).toBe(1);
    expect(h.server.status?.text).toContain("pending changes");
  });

  it.each([
    "DELETE FROM public.customers RETURNING *",
    "UPDATE public.customers SET plan = 'x' RETURNING *",
    "INSERT INTO public.customers (name) VALUES ('x') RETURNING *",
    "WITH d AS (DELETE FROM public.customers RETURNING *) SELECT * FROM d",
    "SELECT * INTO copy FROM public.customers",
    "SELECT 1; DELETE FROM public.customers",
    "CALL purge()",
    "SELEKT * FROM public.customers",
  ])("never refreshes %s", (sql) => {
    const { h, tab } = gridReady(sql);
    h.grid.refresh(tab);
    expect(h.take()).toEqual([]);
    expect(h.w.tab(tab)!.state.kind).toBe("done");
    expect(h.server.status?.text).toContain("Run");
  });

  it("shows a statement without rows as such", () => {
    const { h, tab } = gridReady();
    h.handle({ QueryFinished: { tab, result: { Ok: result(0, { columns: [], rows_affected: "3" }) } } });
    expect(h.grid.visibleRows(tab)).toEqual([]);
  });
});
