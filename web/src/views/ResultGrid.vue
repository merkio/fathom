<script setup lang="ts">
// The rows of one result: virtualised, resizable columns, keyboard operated. Staging and
// editing rules are the grid store's.
import type { QueryResult, Value } from "@protocol";
import Menu from "primevue/menu";
import type { MenuItem } from "primevue/menuitem";
import { computed, nextTick, ref, watch } from "vue";
import { copyText } from "@/lib/clipboard";
import { hasCommand } from "@/lib/platform";
import { display, kindOf } from "@/lib/values";
import { useVirtual } from "@/lib/virtual";
import { cellKey, useGrid } from "@/stores/grid";
import { useKeys } from "@/stores/keys";
import { useServer } from "@/stores/server";
import { useWorkspace } from "@/stores/workspace";
import CellViewer from "./CellViewer.vue";

const props = defineProps<{ tab: number; result: QueryResult }>();
const grid = useGrid();
const shortcuts = useKeys();
const server = useServer();
const workspace = useWorkspace();

const ROW = 28;
const TICK = 36;
const WIDTH = 160;

const scroller = ref<HTMLElement | null>(null);
const state = computed(() => workspace.tab(props.tab)!.grid);
const source = computed(() => grid.source(props.tab));
const visible = computed(() => grid.visibleRows(props.tab));
const { first, last, page, measure, reveal } = useVirtual(scroller, () => visible.value.length, ROW);

const keys = computed(() =>
  props.result.columns.map(
    (c) => !!source.value?.primary_key.some((k) => k.toLowerCase() === c.name.toLowerCase()),
  ),
);

/** Column widths the user set, by tab and column names. */
const widths = ref(new Map<string, number>());
const widthKey = (col: number) => `${props.tab}:${col}:${props.result.columns[col]?.name}`;
const width = (col: number) => widths.value.get(widthKey(col)) ?? WIDTH;
const total = computed(() => TICK + props.result.columns.reduce((n, _, c) => n + width(c), 0));

function resize(col: number, to: number): void {
  widths.value.set(widthKey(col), Math.round(Math.max(48, Math.min(2000, to))));
}

function drag(event: PointerEvent, col: number): void {
  const from = width(col);
  const start = event.clientX;
  const move = (e: PointerEvent) => resize(col, from + e.clientX - start);
  const stop = () => {
    window.removeEventListener("pointermove", move);
    window.removeEventListener("pointerup", stop);
  };
  window.addEventListener("pointermove", move);
  window.addEventListener("pointerup", stop);
  event.preventDefault();
}

/** The focused cell: a row among the visible ones, a column (-1: the tick). */
const cursor = ref({ row: 0, col: 0 });
watch(
  () => props.result,
  () => {
    cursor.value = { row: 0, col: 0 };
    if (scroller.value) scroller.value.scrollTop = 0;
    measure();
  },
);
const row = computed(() => Math.min(cursor.value.row, Math.max(0, visible.value.length - 1)));
const col = computed(() => Math.min(cursor.value.col, props.result.columns.length - 1));

const drawn = computed(() => {
  const out: { r: number; index: number }[] = [];
  for (let i = first.value; i < last.value; i++) out.push({ r: visible.value[i]!, index: i });
  const current = visible.value[row.value];
  if (current !== undefined && (row.value < first.value || row.value >= last.value)) {
    out.push({ r: current, index: row.value });
  }
  return out;
});

const cellId = (index: number, c: number) => `cell-${index}-${c}`;

function move(toRow: number, toCol: number): void {
  cursor.value = {
    row: Math.max(0, Math.min(visible.value.length - 1, toRow)),
    col: Math.max(-1, Math.min(props.result.columns.length - 1, toCol)),
  };
  void nextTick(() => {
    reveal(row.value, ROW);
    document.getElementById(cellId(row.value, col.value))?.scrollIntoView({ block: "nearest", inline: "nearest" });
  });
}

const focusGrid = () => scroller.value?.focus({ preventScroll: true });

// ---- what a cell can do ---------------------------------------------------------------------

const viewing = ref<{ column: string; type: string; value: Value } | null>(null);

function view(r: number, c: number): void {
  const column = props.result.columns[c];
  const value = props.result.rows[r]?.[c];
  if (column && value !== undefined) viewing.value = { column: column.name, type: column.data_type, value };
}

const editable = (r: number, c: number) => !!source.value && !keys.value[c] && !state.value.deleted.has(r);

/** Enter or a double-click: edit where that is possible, else show the whole value. */
function open(r: number, c: number): void {
  if (c < 0) {
    grid.toggleSelected(props.tab, r);
  } else if (state.value.deleted.has(r)) {
    grid.unstageDelete(props.tab, r);
  } else if (editable(r, c) && kindOf(props.result.rows[r]![c]!) !== "bytes") {
    // (Binary opens in the viewer; "Edit cell" still replaces it, for setting NULL.)
    grid.beginEdit(props.tab, r, c);
  } else {
    view(r, c);
  }
}

async function copy(text: string | null, what: string): Promise<void> {
  if (text === null) return;
  if (await copyText(text)) server.info(what);
  else server.error("The browser did not allow copying.");
}

function copyCell(r: number, c: number): void {
  const value = props.result.rows[r]?.[c];
  if (value !== undefined) void copy(value === "Null" ? "" : display(value), "Copied the cell");
}

function copySelection(r: number, c: number): void {
  if (state.value.selected.size) void copy(grid.copySelectedText(props.tab), "Copied the ticked rows");
  else if (c >= 0) copyCell(r, c);
}

// ---- editing --------------------------------------------------------------------------------

/** `ref` callback: the input takes focus when it appears. */
function focusInput(element: unknown): void {
  const input = element as HTMLTextAreaElement | null;
  if (input && document.activeElement !== input) {
    input.focus();
    input.select();
  }
}

/** Enter keeps the text (Shift+Enter is a new line in it), Esc leaves the cell as it was. */
function editKey(event: KeyboardEvent): void {
  if ((event.key === "Enter" && !event.shiftKey) || event.key === "Escape") {
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Enter") grid.commitEdit(props.tab);
    else grid.cancelEdit(props.tab);
    focusGrid();
  }
}

// ---- keyboard and menu ----------------------------------------------------------------------

function onKey(event: KeyboardEvent): void {
  if (event.target !== scroller.value) return;
  const r = visible.value[row.value];
  const c = col.value;
  const command = hasCommand(event);
  const done = () => event.preventDefault();
  if (event.altKey && (event.key === "ArrowLeft" || event.key === "ArrowRight") && c >= 0) {
    done();
    resize(c, width(c) + (event.key === "ArrowRight" ? 24 : -24));
    return;
  }
  if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
    done();
    const cell = document.getElementById(cellId(row.value, c));
    if (cell && r !== undefined) openMenu(r, c, cell);
    return;
  }
  if (command && event.key.toLowerCase() === "c") {
    done();
    if (r !== undefined) copySelection(r, c);
    return;
  }
  const moves: Record<string, [number, number]> = {
    ArrowUp: [row.value - 1, c],
    ArrowDown: [row.value + 1, c],
    ArrowLeft: [row.value, c - 1],
    ArrowRight: [row.value, c + 1],
    PageUp: [row.value - page.value, c],
    PageDown: [row.value + page.value, c],
    Home: [command ? 0 : row.value, 0],
    End: [command ? visible.value.length - 1 : row.value, props.result.columns.length - 1],
  };
  const to = moves[event.key];
  if (to) {
    done();
    move(...to);
    return;
  }
  if (r === undefined) return;
  if (shortcuts.matches("stage_deletion", event)) {
    done();
    grid.stageDeleteSelected(props.tab);
    return;
  }
  if (command) return;
  if (event.key === " ") {
    done();
    grid.toggleSelected(props.tab, r);
  } else if (event.key === "Enter" && event.altKey) {
    done();
    if (c >= 0) view(r, c);
  } else if (event.key === "Enter" || event.key === "F2") {
    done();
    open(r, c);
  }
}

const menu = ref<InstanceType<typeof Menu> | null>(null);
const items = ref<MenuItem[]>([]);

function openMenu(r: number, c: number, anchor: HTMLElement): void {
  const item = (label: string, run: () => void, disabled = false): MenuItem => ({ label, disabled, command: run });
  const ticked = state.value.selected.size;
  items.value = [
    ...(c >= 0
      ? [
          item("View value", () => view(r, c)),
          item("Copy cell", () => copyCell(r, c)),
          item("Edit cell", () => grid.beginEdit(props.tab, r, c), !editable(r, c)),
        ]
      : []),
    item("Copy row", () => void copy(grid.rowsText(props.tab, [r]), "Copied the row")),
    ...(ticked
      ? [item("Copy ticked rows", () => void copy(grid.copySelectedText(props.tab), "Copied the ticked rows"))]
      : []),
    { separator: true },
    item(state.value.selected.has(r) ? "Untick row" : "Tick row", () => grid.toggleSelected(props.tab, r)),
    ...(state.value.deleted.has(r)
      ? [item("Keep row", () => grid.unstageDelete(props.tab, r))]
      : [item("Mark ticked rows for deletion", () => grid.stageDeleteSelected(props.tab), !ticked || !source.value)]),
  ];
  void nextTick(() => menu.value?.show({ currentTarget: anchor, target: scroller.value } as unknown as Event));
}

/** A menu opened on a row gives the focus back to the list the row is in. */
function menuClosed(): void {
  const focused = document.activeElement;
  if (focused === document.body || focused?.closest('[data-pc-name="menu"]')) focusGrid();
}

function context(r: number, index: number, c: number, event: MouseEvent): void {
  cursor.value = { row: index, col: c };
  openMenu(r, c, event.currentTarget as HTMLElement);
}

function click(index: number, c: number): void {
  cursor.value = { row: index, col: c };
  if (!state.value.editing) focusGrid();
}

const allTicked = computed(() => visible.value.length > 0 && visible.value.every((r) => state.value.selected.has(r)));

const staged = (r: number, c: number) => state.value.edits.get(cellKey(r, c));

/** One line, and not the whole of a very long value: the viewer has that. */
function short(value: Value): string {
  const text = display(value);
  return (text.length > 400 ? text.slice(0, 400) : text).replace(/\r?\n/g, "\u21B5");
}
</script>

<template>
  <div
    ref="scroller"
    class="grid"
    role="grid"
    tabindex="0"
    aria-label="Query results"
    aria-multiselectable="true"
    :aria-rowcount="visible.length + 1"
    :aria-colcount="result.columns.length + 1"
    :aria-activedescendant="visible.length ? cellId(row, col) : undefined"
    @scroll="measure"
    @keydown="onKey"
  >
    <div class="header" role="row" aria-rowindex="1" :style="{ width: `${total}px` }">
      <div class="cell tick" role="columnheader" aria-colindex="1">
        <input
          type="checkbox"
          tabindex="-1"
          aria-label="Select all rows"
          :checked="allTicked"
          @change="grid.toggleSelectAll(tab)"
        />
      </div>
      <div
        v-for="(column, c) in result.columns"
        :key="c"
        class="cell head"
        role="columnheader"
        :aria-colindex="c + 2"
        :style="{ width: `${width(c)}px` }"
        :title="`${column.name}  ${column.data_type}`"
      >
        <span class="text">{{ column.name }}</span>
        <span
          class="grip"
          aria-hidden="true"
          title="Drag to resize (Alt+Left and Alt+Right from the keyboard)"
          @pointerdown="drag($event, c)"
        />
      </div>
    </div>
    <div class="body" role="rowgroup" :style="{ height: `${visible.length * ROW}px`, width: `${total}px` }">
      <div
        v-for="{ r, index } in drawn"
        :key="r"
        class="line"
        role="row"
        :class="{ ticked: state.selected.has(r), deleted: state.deleted.has(r) }"
        :style="{ top: `${index * ROW}px`, width: `${total}px` }"
        :aria-rowindex="index + 2"
        :aria-selected="state.selected.has(r)"
      >
        <div
          :id="cellId(index, -1)"
          class="cell tick"
          role="gridcell"
          aria-colindex="1"
          :class="{ focused: index === row && col === -1 }"
          @click="click(index, -1)"
          @contextmenu.prevent="context(r, index, -1, $event)"
        >
          <input
            type="checkbox"
            tabindex="-1"
            :aria-label="`Select row ${r + 1}`"
            :checked="state.selected.has(r)"
            @change="grid.toggleSelected(tab, r)"
          />
        </div>
        <div
          v-for="(value, c) in result.rows[r]"
          :id="cellId(index, c)"
          :key="c"
          class="cell"
          role="gridcell"
          :aria-colindex="c + 2"
          :class="{ focused: index === row && c === col, staged: staged(r, c) !== undefined }"
          :style="{ width: `${width(c)}px` }"
          :aria-readonly="!editable(r, c)"
          @click="click(index, c)"
          @dblclick="open(r, c)"
          @contextmenu.prevent="context(r, index, c, $event)"
        >
          <textarea
            v-if="state.editing?.row === r && state.editing.col === c"
            :ref="focusInput"
            rows="1"
            class="edit"
            :aria-label="`New value of ${result.columns[c]?.name}`"
            :value="state.draft"
            @input="grid.setDraft(tab, ($event.target as HTMLTextAreaElement).value)"
            @keydown="editKey"
            @blur="grid.commitEdit(tab)"
          />
          <span v-else-if="staged(r, c) !== undefined" class="text">{{ staged(r, c) }}</span>
          <span v-else-if="kindOf(value) === 'null'" class="text null">NULL</span>
          <span v-else-if="kindOf(value) === 'bytes'" class="text bytes">{{ display(value) }}</span>
          <span v-else class="text">{{ short(value) }}</span>
        </div>
      </div>
    </div>
    <Menu ref="menu" :model="items" popup append-to="#overlays" aria-label="Cell actions" @hide="menuClosed" />
  </div>
  <CellViewer v-if="viewing" v-bind="viewing" @close="viewing = null" />
</template>

<style scoped>
.grid {
  flex: 1;
  min-height: 0;
  overflow: auto;
  position: relative;
}

.header {
  display: flex;
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--surface);
  height: 28px;
  min-width: 100%;
}

.body {
  position: relative;
}

.line {
  position: absolute;
  left: 0;
  display: flex;
  height: 28px;
}

.line:hover {
  background: var(--surface);
}

.line.ticked {
  background: var(--accent-soft);
}

.line.ticked .tick {
  box-shadow: inset 3px 0 var(--accent);
}

.line.deleted {
  background: var(--danger-soft);
}

.line.deleted .text {
  text-decoration: line-through;
  color: var(--danger);
}

.cell {
  flex: none;
  display: flex;
  align-items: center;
  padding: 0 10px;
  border-right: 1px solid var(--border);
  border-bottom: 1px solid var(--border);
  overflow: hidden;
  position: relative;
}

.cell.tick {
  width: 36px;
  justify-content: center;
  padding: 0;
}

.head {
  color: var(--text-muted);
  font-weight: 600;
}

.text {
  white-space: pre;
  overflow: hidden;
  text-overflow: ellipsis;
}

.null,
.bytes {
  font-style: italic;
  color: var(--text-muted);
}

.cell.staged {
  background: var(--warning-soft);
}

.grid:focus-visible {
  outline-offset: -2px;
}

.grid:focus .cell.focused,
.cell.focused {
  outline: 2px solid var(--border-strong);
  outline-offset: -2px;
}

.grid:focus .cell.focused {
  outline-color: var(--accent);
}

.grip {
  position: absolute;
  top: 0;
  right: 0;
  width: 6px;
  height: 100%;
  cursor: col-resize;
  touch-action: none;
}

.grip:hover {
  background: var(--accent);
}

.edit {
  resize: none;
  overflow: hidden;
  white-space: pre;
  line-height: 18px;
  width: 100%;
  min-height: 22px;
  padding: 0 4px;
  margin: 0 -5px;
  border-radius: 3px;
}
</style>
