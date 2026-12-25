<script setup lang="ts">
import { computed } from "vue";
import { useConnections } from "@/stores/connections";
import { placeOf } from "@/stores/explorer";
import { useServer } from "@/stores/server";
import { useUi } from "@/stores/ui";
import { useWorkspace } from "@/stores/workspace";

const connections = useConnections();
const server = useServer();
const ui = useUi();
const workspace = useWorkspace();

const tab = computed(() => workspace.selectedTab());
const profile = computed(() =>
  tab.value && workspace.isOpen(tab.value.connection) ? connections.find(tab.value.connection) : undefined,
);
const place = computed(() => {
  const p = profile.value;
  if (!p) return "";
  const at = placeOf(p);
  // The tab's real database; a SQLite file is already the place.
  const database = tab.value?.database;
  return database ? `${at} / ${database}` : at || p.name;
});
const ENGINES: Record<string, string> = {
  postgres: "PostgreSQL",
  mysql: "MySQL",
  sqlite: "SQLite",
  clickhouse: "ClickHouse",
};
const cursor = computed(() => (tab.value ? (ui.cursors.get(tab.value.id) ?? { line: 1, column: 1 }) : null));
</script>

<template>
  <footer class="status">
    <span v-if="!server.online" class="warn">Reconnecting...</span>
    <span v-else-if="profile" class="ok">&#x2713; Connected</span>
    <span v-else class="muted">Not connected</span>
    <span v-if="place" class="muted place">{{ place }}</span>
    <span
      class="message"
      :class="server.status?.kind"
      role="status"
      aria-live="polite"
      :title="server.status?.text"
    >
      {{ server.status?.text }}
    </span>
    <template v-if="cursor">
      <span v-if="profile" class="muted">{{ ENGINES[profile.driver_kind] ?? profile.driver_kind }}</span>
      <span class="muted">UTF-8</span>
      <span class="muted">Ln {{ cursor.line }}, Col {{ cursor.column }}</span>
    </template>
  </footer>
</template>

<style scoped>
.status {
  display: flex;
  align-items: flex-start;
  gap: 12px;
  padding: 4px 12px;
  flex: none;
  min-height: 27px;
  background: var(--chrome);
  border-top: 1px solid var(--border);
  font-size: 12px;
  white-space: nowrap;
}

.ok {
  color: var(--success);
}

.warn {
  color: var(--warning);
}

.message {
  flex: 1;
  min-width: 0;
  white-space: pre-wrap;
  overflow: hidden;
  max-height: 4.4em;
  color: var(--text-muted);
  border-left: 1px solid var(--border-strong);
  padding-left: 12px;
}

.message:empty {
  border-left: 0;
}

.message.error {
  color: var(--danger);
}
</style>
