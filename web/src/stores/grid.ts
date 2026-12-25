// Row editing and viewing in the result grid (`presenter/grid.rs`). Nothing here touches the
// database: edits are staged and sent when the user confirms in the review.
import type {
  ApplyOutcome,
  EditableTable,
  QueryResult,
  Result,
  RowChange,
  TableChanges,
  Value,
} from "@protocol";
import { defineStore } from "pinia";
import { display, isNull } from "@/lib/values";
import { engineOf } from "./engines";
import { isReadOnly } from "./form";
import { useConnections } from "./connections";
import { useServer } from "./server";
import { hasPending, newGrid, type GridState } from "./types";
import { schemasOf, useWorkspace } from "./workspace";

/** Typing exactly this sets a cell to NULL. */
export const NULL_TEXT = "NULL";

export interface ReviewLine {
  kind: "update" | "delete";
  /** The row's index in the result. */
  index: number;
  /** The row's primary key, for display. */
  row: string;
  /** `[column, old, new]` for updates. */
  columns: [string, string, string][];
  /** A readable name for a delete (the row's first non-key text). */
  label: string;
}

export const cellKey = (row: number, col: number) => `${row},${col}`;

function parseKey(key: string): [number, number] {
  const [row, col] = key.split(",").map(Number);
  return [row!, col!];
}

const show = (value: Value) => (isNull(value) ? NULL_TEXT : display(value));
const sorted = (values: Iterable<number>) => [...new Set(values)].sort((a, b) => a - b);
const isKeyColumn = (source: EditableTable, column: string) =>
  source.primary_key.some((k) => k.toLowerCase() === column.toLowerCase());

export const useGrid = defineStore("grid", () => {
  const workspace = () => useWorkspace();
  const gridOf = (id: number): GridState | undefined => workspace().tab(id)?.grid;

  function resultOf(id: number): QueryResult | null {
    const state = workspace().tab(id)?.state;
    return state?.kind === "done" ? state.result : null;
  }

  const isReadOnlyConnection = (connection: string) => {
    const profile = useConnections().find(connection);
    return !!profile && isReadOnly(profile);
  };

  /** The table this tab's result can be edited in, or `null`. Cached until the next result. */
  function source(id: number): EditableTable | null {
    const t = workspace().tab(id);
    if (!t) return null;
    if (t.grid.source !== undefined) return t.grid.source;
    // No result yet: say "no" without remembering it.
    const result = resultOf(id);
    const o = workspace().openOf(t.session);
    // Wait for the schema instead of caching a "no" that only means "not loaded yet".
    if (!result || !o || o.schema.kind !== "ready") return null;
    let found: EditableTable | null = null;
    if (!isReadOnlyConnection(t.connection)) {
      const fallback = o.dialect.databases === "Shared" ? t.ranIn : null;
      found = engineOf(o.session)!.editableSource(t.executed, fallback);
      // The result must carry every key column under its own name.
      if (
        found &&
        !found.primary_key.every((k) =>
          result.columns.some((c) => c.name.toLowerCase() === k.toLowerCase()),
        )
      ) {
        found = null;
      }
    }
    t.grid.source = found;
    return found;
  }

  function beginEdit(id: number, row: number, col: number): void {
    const t = workspace().tab(id);
    if (!t || t.switching !== null) return;
    const from = source(id);
    const result = resultOf(id);
    const column = result?.columns[col];
    const values = result?.rows[row];
    if (!from || !column || !values || isKeyColumn(from, column.name)) return;
    if (t.grid.deleted.has(row)) return;
    const original = values[col] ?? "Null";
    t.grid.draft = t.grid.edits.get(cellKey(row, col)) ?? show(original);
    t.grid.editing = { row, col };
  }

  /** Keeps the typed text as a staged edit (or drops it when it equals the stored value). */
  function commitEdit(id: number): void {
    const grid = gridOf(id);
    if (!grid?.editing) return;
    const { row, col } = grid.editing;
    const value = resultOf(id)?.rows[row]?.[col];
    const original = value === undefined ? null : show(value);
    const draft = grid.draft;
    grid.draft = "";
    grid.editing = null;
    if (draft === original) grid.edits.delete(cellKey(row, col));
    else grid.edits.set(cellKey(row, col), draft);
  }

  function cancelEdit(id: number): void {
    const grid = gridOf(id);
    if (grid) {
      grid.editing = null;
      grid.draft = "";
    }
  }

  function setDraft(id: number, text: string): void {
    const grid = gridOf(id);
    if (grid?.editing) grid.draft = text;
  }

  function toggleSelected(id: number, row: number): void {
    const grid = gridOf(id);
    if (grid && !grid.selected.delete(row)) grid.selected.add(row);
  }

  function stageDeleteSelected(id: number): void {
    const t = workspace().tab(id);
    if (!t || t.switching !== null || !source(id)) return;
    for (const row of t.grid.selected) {
      for (const key of [...t.grid.edits.keys()]) {
        if (parseKey(key)[0] === row) t.grid.edits.delete(key);
      }
      t.grid.deleted.add(row);
    }
    t.grid.selected.clear();
  }

  function unstageDelete(id: number, row: number): void {
    gridOf(id)?.deleted.delete(row);
  }

  /** Takes back everything staged for one row. Closes the review when nothing is left. */
  function unstageRow(id: number, row: number): void {
    const grid = gridOf(id);
    if (!grid) return;
    for (const key of [...grid.edits.keys()]) if (parseKey(key)[0] === row) grid.edits.delete(key);
    grid.deleted.delete(row);
    if (!hasPending(grid)) grid.reviewOpen = false;
  }

  function discard(id: number): void {
    const grid = gridOf(id);
    if (!grid) return;
    grid.edits.clear();
    grid.deleted.clear();
    grid.selected.clear();
    grid.editing = null;
    grid.draft = "";
    grid.reviewOpen = false;
  }

  function openReview(id: number): void {
    const grid = gridOf(id);
    if (grid && hasPending(grid)) grid.reviewOpen = true;
  }

  function closeReview(id: number): void {
    const grid = gridOf(id);
    if (grid && !grid.applying) grid.reviewOpen = false;
  }

  function keyOf(from: EditableTable, result: QueryResult, row: number): [string, Value][] | null {
    const values = result.rows[row];
    if (!values) return null;
    const out: [string, Value][] = [];
    for (const name of from.primary_key) {
      const at = result.columns.findIndex((c) => c.name.toLowerCase() === name.toLowerCase());
      const value = values[at];
      if (value === undefined) return null;
      out.push([name, value]);
    }
    return out;
  }

  const valueOfDraft = (text: string): Value => (text === NULL_TEXT ? "Null" : { Text: text });

  /** The staged changes, keyed by primary key values of the result the user is looking at. */
  function stagedChanges(id: number): TableChanges | null {
    const from = source(id);
    const t = workspace().tab(id);
    const result = resultOf(id);
    const o = workspace().openOf(t?.session ?? null);
    if (!from || !t || !result || o?.schema.kind !== "ready") return null;
    const table = schemasOf(o.schema.value)
      .find((s) => s.name === from.schema)
      ?.tables.find((x) => x.name === from.table);
    if (!table) return null;
    const changes: RowChange[] = [];
    const edits = [...t.grid.edits].map(([key, text]) => [...parseKey(key), text] as const);
    edits.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    for (const row of sorted(edits.map((e) => e[0]))) {
      if (t.grid.deleted.has(row)) continue;
      const key = keyOf(from, result, row);
      if (!key) return null;
      const set: [string, Value][] = edits
        .filter((e) => e[0] === row)
        .flatMap(([, col, text]) => {
          const name = result.columns[col]?.name;
          return name === undefined ? [] : [[name, valueOfDraft(text)] as [string, Value]];
        });
      changes.push({ Update: { key, set } });
    }
    for (const row of sorted(t.grid.deleted)) {
      const key = keyOf(from, result, row);
      if (!key) return null;
      changes.push({ Delete: { key } });
    }
    return {
      schema: from.schema,
      table: from.table,
      column_types: table.columns.map((c) => [c.name, c.data_type]),
      changes,
    };
  }

  /** What the review lists, in grid order. */
  function reviewLines(id: number): ReviewLine[] {
    const from = source(id);
    const result = resultOf(id);
    const grid = gridOf(id);
    if (!from || !result || !grid) return [];
    const edits = [...grid.edits].map(([key, text]) => [...parseKey(key), text] as const);
    edits.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    return sorted([...edits.map((e) => e[0]), ...grid.deleted]).map((index) => {
      const row = keyOf(from, result, index)?.map(([, v]) => display(v)).join(", ") ?? "";
      if (grid.deleted.has(index)) {
        const values = result.rows[index] ?? [];
        const at = values.findIndex(
          (v, i) =>
            typeof v === "object" && "Text" in v && !isKeyColumn(from, result.columns[i]?.name ?? ""),
        );
        return { kind: "delete", index, row, columns: [], label: at < 0 ? "" : display(values[at]!) };
      }
      const columns = edits
        .filter((e) => e[0] === index)
        .flatMap(([, col, text]): [string, string, string][] => {
          const name = result.columns[col]?.name;
          const old = result.rows[index]?.[col];
          return name === undefined ? [] : [[name, old === undefined ? "" : show(old), text]];
        });
      return { kind: "update", index, row, columns, label: "" };
    });
  }

  /** Whether a failure part-way leaves nothing applied for this tab's database. */
  function appliesAtomically(id: number): boolean {
    const t = workspace().tab(id);
    return !t || workspace().dialectOf(t.connection).name !== "clickhouse";
  }

  // ---- viewing: filter, selection, copy, refresh -------------------------------------------

  /** Indexes of the result rows that match the filter. */
  function visibleRows(id: number): number[] {
    const result = resultOf(id);
    if (!result) return [];
    const filter = gridOf(id)?.filter.trim().toLowerCase() ?? "";
    const all = result.rows.map((_, i) => i);
    if (!filter) return all;
    return all.filter((i) => result.rows[i]!.some((v) => display(v).toLowerCase().includes(filter)));
  }

  function toggleFilter(id: number): void {
    const grid = gridOf(id);
    if (!grid) return;
    grid.filterOpen = !grid.filterOpen;
    if (!grid.filterOpen) grid.filter = "";
  }

  function setFilter(id: number, text: string): void {
    const grid = gridOf(id);
    if (grid) grid.filter = text;
  }

  function toggleSelectAll(id: number): void {
    const visible = visibleRows(id);
    const grid = gridOf(id);
    if (!grid) return;
    const all = visible.length > 0 && visible.every((r) => grid.selected.has(r));
    for (const row of visible) {
      if (all) grid.selected.delete(row);
      else grid.selected.add(row);
    }
  }

  /** NULL is an empty cell; tabs and line breaks inside a value become spaces. */
  function cellText(value: Value): string {
    return isNull(value) ? "" : display(value).replace(/[\t\n\r]/g, " ");
  }

  /** The given rows as tab-separated text with a header line, ready for a spreadsheet. */
  function rowsText(id: number, rows: Iterable<number>): string | null {
    const result = resultOf(id);
    const wanted = sorted(rows);
    if (!result || !wanted.length) return null;
    const header = result.columns.map((c) => c.name.replace(/[\t\n\r]/g, " ")).join("\t");
    const lines = wanted.flatMap((i) => {
      const row = result.rows[i];
      return row ? [row.map(cellText).join("\t")] : [];
    });
    return [header, ...lines].join("\n");
  }

  function copySelectedText(id: number): string | null {
    return rowsText(id, gridOf(id)?.selected ?? []);
  }

  /** "Edit": starts typing in the first editable cell of the first ticked row. */
  function editSelectedRow(id: number): void {
    const row = sorted(gridOf(id)?.selected ?? [])[0];
    const from = source(id);
    if (row === undefined || !from) return;
    const col = resultOf(id)?.columns.findIndex((c) => !isKeyColumn(from, c.name)) ?? -1;
    if (col >= 0) beginEdit(id, row, col);
  }

  /** Runs the statement again, unless that could change something or drop staged edits. */
  function refresh(id: number): void {
    const t = workspace().tab(id);
    if (!t) return;
    if (hasPending(t.grid)) {
      useServer().error("Apply or discard the pending changes first; a refresh would drop them.");
      return;
    }
    if (t.state.kind === "running") return;
    if (!workspace().rerunExecuted(id)) {
      useServer().error(
        "Refresh only repeats plain reads, and this statement does more than read (or Fathom cannot tell). Use Run to execute it again.",
      );
    }
  }

  /** Sends the reviewed changes. Only called from the review's Apply button. */
  function apply(id: number): void {
    const grid = gridOf(id);
    if (!grid || grid.applying || !hasPending(grid)) return;
    const changes = stagedChanges(id);
    if (!changes) {
      useServer().error("These results can no longer be edited; nothing was changed.");
      return;
    }
    const session = workspace().runnableSession(id);
    if (session === null) return;
    grid.applying = useServer().send({ ApplyChanges: { tab: id, session, changes } });
  }

  function onApplied(id: number, result: Result<ApplyOutcome, string>): void {
    const server = useServer();
    const t = workspace().tab(id);
    if ("Err" in result) {
      // The staged edits stay so nothing the user typed is lost.
      if (t) t.grid.applying = false;
      server.error(result.Err);
      return;
    }
    const { applied, atomic, in_open_transaction } = result.Ok;
    let note = in_open_transaction
      ? `Applied ${applied} change(s) inside your open transaction. They are NOT committed yet: COMMIT keeps them, ROLLBACK undoes them`
      : atomic
        ? `Applied ${applied} change(s) in one transaction`
        : `Applied ${applied} change(s)`;
    if (t) t.grid = newGrid();
    // Show what the database has now: run the same statement again.
    if (!workspace().rerunExecuted(id)) note += ". Run the statement again to see them";
    server.info(note);
  }

  return {
    source,
    beginEdit,
    commitEdit,
    cancelEdit,
    setDraft,
    toggleSelected,
    stageDeleteSelected,
    unstageDelete,
    unstageRow,
    discard,
    openReview,
    closeReview,
    stagedChanges,
    reviewLines,
    appliesAtomically,
    visibleRows,
    toggleFilter,
    setFilter,
    toggleSelectAll,
    rowsText,
    copySelectedText,
    cellText,
    editSelectedRow,
    refresh,
    apply,
    onApplied,
  };
});
