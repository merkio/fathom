<script setup lang="ts">
// "Database instances": choose which databases of each connection the explorer shows.
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { useConnections } from "@/stores/connections";
import { isDeclared } from "@/stores/form";
import { useLayout, type InstanceTab } from "@/stores/layout";
import { useWorkspace } from "@/stores/workspace";

const connections = useConnections();
const layout = useLayout();
const workspace = useWorkspace();

const state = computed(() => layout.instances!);
const profile = computed(() => (state.value.selected ? connections.find(state.value.selected) : undefined));
const rows = computed(() => layout.visibleRows());
const connected = computed(() => !!state.value.selected && workspace.isOpen(state.value.selected));
const total = computed(() => (state.value.selected ? layout.databasesOf(state.value.selected).length : 0));

const TABS: [InstanceTab, string][] = [
  ["databases", "Databases"],
  ["connection", "Connection"],
];

function arrows(event: KeyboardEvent): void {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  event.preventDefault();
  state.value.tab = state.value.tab === "databases" ? "connection" : "databases";
  document.getElementById(`instance-tab-${state.value.tab}`)?.focus();
}

function edit(): void {
  const id = state.value.selected!;
  layout.closeInstances();
  connections.edit(id);
}

function add(): void {
  layout.closeInstances();
  connections.newConnection();
}

const details = computed(() => {
  const p = profile.value;
  if (!p) return [];
  return [
    ["Engine", p.driver_kind],
    ["Host", p.host],
    ["Port", p.port === null ? "default" : String(p.port)],
    ["Default database", p.database ?? "-"],
    ["User", p.username],
  ];
});
</script>

<template>
  <AppDialog title="Database instances" width="860px" @close="layout.closeInstances()">
    <template #subtitle>
      <p class="muted">Connect once. Choose exactly what appears in your explorer.</p>
    </template>
    <div class="columns">
      <div class="instances">
        <h2 class="section-label">{{ connections.list.length }} {{ connections.list.length === 1 ? "instance" : "instances" }}</h2>
        <button
          v-for="c in connections.list"
          :key="c.id"
          type="button"
          class="instance"
          :aria-pressed="state.selected === c.id"
          @click="layout.selectInstance(c.id)"
        >
          <span class="name">{{ c.name }}</span>
          <span class="small muted">
            {{ c.driver_kind }} &middot; {{ workspace.isOpen(c.id) ? "Connected" : "Disconnected" }}
          </span>
        </button>
        <button type="button" class="btn" @click="add">+ Add instance</button>
      </div>
      <div class="selected">
        <p v-if="!profile" class="muted">Add an instance to get started</p>
        <template v-else>
          <div class="row">
            <h2>{{ profile.name }}</h2>
            <span class="spacer" />
            <button v-if="!isDeclared(profile)" type="button" class="link" @click="edit">
              Edit connection...
            </button>
            <span v-else class="muted small">Declared in fathom.toml</span>
          </div>
          <p class="muted">{{ profile.host }}:{{ profile.port ?? "default" }}</p>
          <div class="tabs" role="tablist" aria-label="Instance">
            <button
              v-for="[value, label] in TABS"
              :id="`instance-tab-${value}`"
              :key="value"
              type="button"
              role="tab"
              aria-controls="instance-panel"
              :aria-selected="state.tab === value"
              :tabindex="state.tab === value ? 0 : -1"
              @click="state.tab = value"
              @keydown="arrows"
            >
              {{ label }}
            </button>
          </div>
          <div id="instance-panel" role="tabpanel" :aria-labelledby="`instance-tab-${state.tab}`">
            <template v-if="state.tab === 'databases'">
              <input
                v-model="state.search"
                type="search"
                class="search"
                placeholder="Search databases..."
                aria-label="Search databases"
              />
              <div class="row">
                <button type="button" class="link" @click="layout.selectAllDatabases()">Select all</button>
                <span class="spacer" />
                <button type="button" class="link" @click="layout.refreshInstanceDatabases()">
                  Refresh list
                </button>
              </div>
              <p v-if="!rows.length" class="muted">
                {{ connected ? "No databases match." : "Connect to this instance to list its databases." }}
              </p>
              <ul v-else>
                <li v-for="db in rows" :key="db.name">
                  <label class="row">
                    <input
                      type="checkbox"
                      :checked="state.checked.has(db.name)"
                      @change="layout.toggleDatabase(db.name)"
                    />
                    <span>{{ db.name }}</span>
                  </label>
                  <span class="muted">{{ db.counted ? `${db.tables} tables` : "not open" }}</span>
                </li>
              </ul>
              <p class="small muted">
                {{ state.checked.size }} of {{ total }} databases selected &middot; Hiding does not disconnect
                a database.
              </p>
            </template>
            <template v-else>
              <dl>
                <template v-for="[label, value] in details" :key="label">
                  <dt class="muted">{{ label }}</dt>
                  <dd>{{ value }}</dd>
                </template>
              </dl>
              <p class="small muted">Passwords are never shown here.</p>
            </template>
          </div>
        </template>
      </div>
    </div>
    <template #footer>
      <span class="small muted">Visibility is saved per instance in this workspace.</span>
      <span class="spacer" />
      <button type="button" class="btn" @click="layout.closeInstances()">Cancel</button>
      <button
        type="button"
        class="btn primary"
        :disabled="!state.selected"
        @click="layout.saveVisibility()"
      >
        Save visibility
      </button>
    </template>
  </AppDialog>
</template>

<style scoped>
.columns {
  display: grid;
  grid-template-columns: 240px 1fr;
  gap: 16px;
  height: 420px;
  border-top: 1px solid var(--border);
  padding-top: 10px;
}

.instances {
  display: flex;
  flex-direction: column;
  gap: 4px;
  overflow: auto;
  border-right: 1px solid var(--border);
  padding-right: 12px;
}

.instance {
  display: flex;
  flex-direction: column;
  text-align: left;
  border: 0;
  border-radius: 6px;
  background: none;
  padding: 7px 10px;
  cursor: pointer;
}

.instance[aria-pressed="true"] {
  background: var(--accent-soft);
}

.instance[aria-pressed="true"] .name {
  color: var(--accent-text);
}

.instance[aria-pressed="true"] .muted {
  color: var(--text);
}

.selected {
  overflow: auto;
  min-width: 0;
}

.tabs {
  display: flex;
  gap: 4px;
  border-bottom: 1px solid var(--border);
  margin: 8px 0;
}

.tabs button {
  border: 0;
  border-bottom: 2px solid transparent;
  background: none;
  padding: 4px 8px;
  color: var(--text-muted);
  cursor: pointer;
}

.tabs button[aria-selected="true"] {
  color: var(--text);
  border-bottom-color: var(--accent);
}

.search {
  width: 100%;
  margin-bottom: 6px;
}

ul {
  list-style: none;
  margin: 6px 0;
  padding: 0;
  max-height: 210px;
  overflow: auto;
}

li {
  display: flex;
  justify-content: space-between;
  padding: 2px 4px;
}

dl {
  display: grid;
  grid-template-columns: 130px 1fr;
  gap: 4px 8px;
  margin: 0 0 10px;
}

dd {
  margin: 0;
  overflow-wrap: anywhere;
}
</style>
