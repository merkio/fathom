<script setup lang="ts">
// The left column: the tree of servers, databases, schemas and tables, then saved queries.
import Menu from "primevue/menu";
import type { MenuItem } from "primevue/menuitem";
import { computed, nextTick, ref, watch } from "vue";
import Icon from "@/components/Icon.vue";
import { useVirtual } from "@/lib/virtual";
import { useBackup } from "@/stores/backup";
import { useConnections } from "@/stores/connections";
import { useExplorer, type TreeNode } from "@/stores/explorer";
import { useExport } from "@/stores/export";
import { isDeclared } from "@/stores/form";
import { useLayout } from "@/stores/layout";
import { useWorkspace } from "@/stores/workspace";
import SavedList from "./SavedList.vue";

const ROW = 26;
const backup = useBackup();
const connections = useConnections();
const ex = useExport();
const explorer = useExplorer();
const layout = useLayout();
const workspace = useWorkspace();

const tree = ref<HTMLElement | null>(null);
const rows = computed(() => explorer.nodes);
const { first, last, page, measure, reveal } = useVirtual(tree, () => rows.value.length, ROW);

/** The row the keyboard is on. */
const active = computed(() => {
  const at = rows.value.findIndex((n) => n.key === explorer.selected);
  return at >= 0 ? at : 0;
});

const shown = computed(() => {
  const slice = rows.value.slice(first.value, last.value).map((node, i) => ({ node, index: first.value + i }));
  // The active row is always drawn, so that `aria-activedescendant` has something to name.
  const current = rows.value[active.value];
  if (current && (active.value < first.value || active.value >= last.value)) {
    slice.push({ node: current, index: active.value });
  }
  return slice;
});

const rowId = (index: number) => `tree-row-${index}`;

watch(
  () => explorer.filter,
  () => {
    if (tree.value) tree.value.scrollTop = 0;
    measure();
  },
);

function move(to: number): void {
  const at = Math.min(rows.value.length - 1, Math.max(0, to));
  const node = rows.value[at];
  if (!node) return;
  explorer.selected = node.key;
  void nextTick(() => reveal(at));
}

function parentOf(index: number): number {
  const level = rows.value[index]!.level;
  for (let i = index - 1; i >= 0; i--) if (rows.value[i]!.level < level) return i;
  return index;
}

function onKey(event: KeyboardEvent): void {
  const at = active.value;
  const node = rows.value[at];
  if (!node || event.ctrlKey || event.metaKey || event.altKey) return;
  const handled = () => event.preventDefault();
  if (event.key === " " && event.shiftKey && node.kind === "table") {
    event.preventDefault();
    ex.togglePicked(node.session!, node.schema!, node.table!.name);
    return;
  }
  if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
    handled();
    const element = document.getElementById(rowId(at));
    if (element) openMenu(node, element, element);
    return;
  }
  switch (event.key) {
    case "ArrowDown":
      handled();
      move(at + 1);
      break;
    case "ArrowUp":
      handled();
      move(at - 1);
      break;
    case "Home":
      handled();
      move(0);
      break;
    case "End":
      handled();
      move(rows.value.length - 1);
      break;
    case "PageDown":
      handled();
      move(at + page.value);
      break;
    case "PageUp":
      handled();
      move(at - page.value);
      break;
    case "ArrowRight":
      handled();
      if (node.expanded === false) explorer.setExpanded(node, true);
      else if (node.expanded) move(at + 1);
      break;
    case "ArrowLeft":
      handled();
      if (node.expanded) explorer.setExpanded(node, false);
      else move(parentOf(at));
      break;
    case "Enter":
    case " ":
      handled();
      explorer.activate(node);
      break;
    default:
      // Type a letter to jump to the next row that starts with it.
      if (event.key.length === 1) {
        const letter = event.key.toLowerCase();
        const order = [...rows.value.keys()].map((i) => (at + 1 + i) % rows.value.length);
        const found = order.find((i) => rows.value[i]!.label.toLowerCase().startsWith(letter));
        if (found !== undefined) move(found);
      }
  }
}

// ---- menus ---------------------------------------------------------------------------------

const menu = ref<InstanceType<typeof Menu> | null>(null);
const items = ref<MenuItem[]>([]);
const menuLabel = ref("");

function actions(node: TreeNode): MenuItem[] {
  const id = node.connection;
  const profile = connections.find(id);
  if (!profile) return [];
  const item = (label: string, run: () => void, disabled = false): MenuItem => ({
    label,
    disabled,
    command: run,
  });
  if (node.kind === "instance") {
    const session = node.session;
    const open: MenuItem[] =
      workspace.isOpen(id) && session !== undefined
        ? [
            item("New query", () => workspace.newTab(session)),
            item("Refresh schema", () => workspace.refreshConnection(id)),
            item("Disconnect", () => workspace.disconnect(session)),
          ]
        : [item("Connect", () => connections.connect(id), connections.connecting.has(id))];
    const edit: MenuItem[] = isDeclared(profile)
      ? [{ label: "Declared in fathom.toml", disabled: true }]
      : [item("Edit...", () => connections.edit(id)), item("Delete", () => connections.requestDelete(id))];
    const backups: MenuItem[] = [
      ...(workspace.isOpen(id) ? [item("Back up...", () => backup.openBackup(id))] : []),
      item("Restore a backup...", () => backup.openRestore(id)),
    ];
    return [...open, { separator: true }, ...backups, { separator: true }, ...edit];
  }
  if (node.kind === "database" && node.database?.accessible) {
    const name = node.database.name;
    return [
      item("New query here", () => workspace.newQueryIn(id, name)),
      item("Refresh", () => workspace.refreshDatabase(id, name)),
      item("Close", () => workspace.closeDatabase(id, name), !node.database.closable),
      { separator: true },
      item("Back up...", () => backup.openBackup(id, name)),
      ...(node.database.system ? [] : [item("Restore into...", () => backup.openRestore(id, name))]),
    ];
  }
  if (node.kind === "table") {
    const [session, schema, table] = [node.session!, node.schema!, node.table!.name];
    const n = ex.tableCount(session, schema, table);
    return [
      item("Open", () => explorer.activate(node)),
      item(n > 1 ? `Export ${n} tables...` : "Export...", () => ex.exportTables(session, schema, table)),
      item(
        ex.isPicked(session, schema, table) ? "Remove from the export selection" : "Select for export",
        () => ex.togglePicked(session, schema, table),
      ),
    ];
  }
  return [];
}

function openMenu(node: TreeNode, anchor: HTMLElement, returnTo: HTMLElement): void {
  explorer.selected = node.key;
  const found = actions(node);
  if (!found.length) return;
  items.value = found;
  menuLabel.value = `Actions for ${node.label}`;
  void nextTick(() => {
    // The menu positions itself at, and gives focus back to, the event's current target.
    menu.value?.show({ currentTarget: anchor, target: returnTo } as unknown as Event);
  });
}

/** A menu opened on a row gives the focus back to the list the row is in. */
function onMenuClosed(): void {
  const focused = document.activeElement;
  if (focused === document.body || focused?.closest('[data-pc-name="menu"]')) tree.value?.focus();
}

const hasMenu = (node: TreeNode) =>
  node.kind === "instance" || node.kind === "table" || !!(node.kind === "database" && node.database?.accessible);

const picked = (node: TreeNode) =>
  node.kind === "table" && ex.isPicked(node.session!, node.schema!, node.table!.name);

function click(node: TreeNode, event: MouseEvent): void {
  explorer.selected = node.key;
  tree.value?.focus();
  // Ctrl+click picks tables to export together.
  if (node.kind === "table" && (event.ctrlKey || event.metaKey)) {
    ex.togglePicked(node.session!, node.schema!, node.table!.name);
    return;
  }
  // A connected instance has its arrow; clicking the name only selects it.
  if (node.kind === "instance" && node.expanded !== null) return;
  explorer.activate(node);
}

function toggle(node: TreeNode): void {
  explorer.selected = node.key;
  tree.value?.focus();
  explorer.setExpanded(node, !node.expanded);
}

function tooltip(node: TreeNode): string | undefined {
  if (node.kind === "column" || node.kind === "instance") return `${node.label}  ${node.detail}`;
  if (node.kind === "table") {
    return node
      .table!.columns.map(
        (c) =>
          `${c.name}  ${c.data_type}${node.table!.primary_key.includes(c.name) ? "  PK" : ""}${c.nullable ? "" : "  NOT NULL"}`,
      )
      .join("\n");
  }
  return node.tone === "error" ? node.label : undefined;
}

const ICONS = {
  instance: "server",
  database: "database",
  schema: "schema",
  table: "table",
  column: "column",
} as const;

function icon(node: TreeNode) {
  if (node.kind === "table" && node.tableKind === "View") return "view";
  if (node.kind === "column") return node.primary ? "key" : "column";
  return node.kind in ICONS ? ICONS[node.kind as keyof typeof ICONS] : null;
}
</script>

<template>
  <nav class="explorer" aria-label="Explorer">
    <div class="head">
      <h2 class="section-label">Explorer</h2>
      <span class="spacer" />
      <button
        type="button"
        class="btn quiet icon"
        aria-label="Add a database instance"
        title="Add a database instance"
        @click="connections.newConnection()"
      >
        <Icon name="plus" />
      </button>
    </div>
    <div class="search">
      <Icon name="search" />
      <input v-model="explorer.filter" type="search" placeholder="Find an object..." aria-label="Find an object" />
    </div>
    <div class="options">
      <label class="row">
        <input
          type="checkbox"
          :checked="layout.prefs.all_databases"
          title="Also list system databases and ones you may not open"
          @change="layout.toggle('all_databases')"
        />
        All databases
      </label>
      <span class="spacer" />
      <button type="button" class="link" @click="layout.openInstances(null)">Manage...</button>
    </div>

    <div v-if="connections.problems.length" class="problems" role="alert">
      <p v-for="problem in connections.problems" :key="problem">{{ problem }}</p>
    </div>
    <div v-if="!connections.list.length" class="empty">
      <p class="muted">No instances yet.</p>
      <button type="button" class="link" @click="connections.newConnection()">Add a database instance</button>
    </div>

    <div
      v-show="connections.list.length"
      ref="tree"
      class="tree"
      role="tree"
      tabindex="0"
      aria-label="Database objects"
      :aria-activedescendant="rows.length ? rowId(active) : undefined"
      @scroll="measure"
      @keydown="onKey"
    >
      <div class="sizer" role="presentation" :style="{ height: `${rows.length * ROW}px` }">
        <div
          v-for="{ node, index } in shown"
          :id="rowId(index)"
          :key="node.key"
          role="treeitem"
          class="node"
          :class="[
            node.kind,
            node.tone,
            { active: index === active, selected: node.key === explorer.selected, picked: picked(node) },
          ]"
          :style="{ top: `${index * ROW}px`, paddingLeft: `${(node.level - 1) * 14 + 4}px` }"
          :aria-level="node.level"
          :aria-posinset="node.posinset"
          :aria-setsize="node.setsize"
          :aria-expanded="node.expanded === null ? undefined : node.expanded"
          :aria-selected="node.key === explorer.selected"
          :title="tooltip(node)"
          @click="click(node, $event)"
          @contextmenu.prevent="openMenu(node, $event.currentTarget as HTMLElement, tree!)"
        >
          <span
            v-if="node.expanded !== null"
            class="twisty"
            :class="{ open: node.expanded }"
            aria-hidden="true"
            @click.stop="toggle(node)"
          >
            <Icon name="chevron" :size="12" />
          </span>
          <span v-else class="twisty" aria-hidden="true" />
          <span v-if="node.tone === 'loading'" class="spinner" aria-hidden="true" />
          <Icon
            v-else-if="icon(node)"
            :name="icon(node)!"
            :class="{ connected: node.kind === 'instance' && node.expanded !== null }"
          />
          <span class="label">{{ node.label }}</span>
          <span v-if="picked(node)" class="mark" title="Selected for export">
            <Icon name="check" :size="11" /><span class="sr-only">selected for export</span>
          </span>
          <span v-if="node.detail" class="detail">{{ node.detail }}</span>
          <span
            v-if="hasMenu(node)"
            class="more"
            aria-hidden="true"
            :title="`Actions for ${node.label}`"
            @click.stop="openMenu(node, $event.currentTarget as HTMLElement, tree!)"
          >
            <Icon name="more" />
          </span>
        </div>
      </div>
    </div>

    <Menu ref="menu" :model="items" popup append-to="#overlays" :aria-label="menuLabel" @hide="onMenuClosed" />
    <SavedList />
  </nav>
</template>

<style scoped>
.explorer {
  display: flex;
  flex-direction: column;
  min-height: 0;
  height: 100%;
  background: var(--surface);
}

.head,
.options {
  display: flex;
  align-items: center;
  padding: 6px 10px 0;
}

.head h2 {
  font-size: 10.5px;
}

.search {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 6px 10px 0;
  padding: 0 8px;
  border: 1px solid var(--border-strong);
  border-radius: 6px;
  background: var(--bg);
  color: var(--text-muted);
}

.search:focus-within {
  border-color: var(--accent);
}

.search input {
  flex: 1;
  min-width: 0;
  border: 0;
  background: none;
  padding-left: 0;
  color: var(--text);
}

.options {
  font-size: 12px;
  padding-bottom: 4px;
}

.options label {
  gap: 6px;
}

.problems,
.empty {
  padding: 4px 10px;
  font-size: 12px;
}

.problems {
  color: var(--danger);
  overflow-wrap: anywhere;
}

.tree {
  flex: 1;
  min-height: 80px;
  overflow: auto;
  padding: 0 4px;
}

.tree:focus-visible {
  outline-offset: -2px;
}

.sizer {
  position: relative;
}

.node {
  position: absolute;
  left: 0;
  right: 0;
  height: 26px;
  display: flex;
  align-items: center;
  gap: 6px;
  padding-right: 4px;
  border-radius: 6px;
  white-space: nowrap;
  cursor: pointer;
}

.node:hover {
  background: var(--chrome);
}

.node.selected {
  background: var(--accent-soft);
}

.tree:focus-visible .node.active {
  outline: 2px solid var(--accent);
}

.node.picked {
  background: var(--accent-soft);
}

.mark {
  display: inline-flex;
}

.node.instance .label {
  font-weight: 600;
}

.node.column {
  font-size: 12px;
}

.node.message {
  cursor: default;
  color: var(--text-muted);
}

.node.message.link {
  color: var(--accent-text);
  cursor: pointer;
}

.node.message.error {
  color: var(--danger);
}

.node svg {
  color: var(--text-muted);
}

.node svg.connected {
  color: var(--success);
}

.twisty {
  width: 14px;
  flex: none;
  display: inline-flex;
  justify-content: center;
}

.twisty.open svg {
  transform: rotate(90deg);
}

.label {
  overflow: hidden;
  text-overflow: ellipsis;
  min-width: 0;
  flex: 0 1 auto;
}

.detail {
  color: var(--text-muted);
  font-size: 11px;
  overflow: hidden;
  text-overflow: ellipsis;
  flex: 1 1 0;
  text-align: right;
  min-width: 0;
}

.more {
  margin-left: auto;
  display: inline-flex;
  padding: 2px 4px;
  border-radius: 4px;
  visibility: hidden;
}

.detail + .more {
  margin-left: 0;
}

.more:hover {
  background: var(--border);
}

.node:hover .more,
.node.selected .more,
.node.instance .more {
  visibility: visible;
}
</style>
