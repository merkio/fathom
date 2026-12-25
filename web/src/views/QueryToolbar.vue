<script setup lang="ts">
// The connection and database of the tab, and what can be done with its SQL.
import { computed } from "vue";
import Icon from "@/components/Icon.vue";
import { placeOf } from "@/stores/explorer";
import { useConnections } from "@/stores/connections";
import { useKeys } from "@/stores/keys";
import { useLayout } from "@/stores/layout";
import { useScripts } from "@/stores/scripts";
import { useSaved } from "@/stores/saved";
import { useWorkspace } from "@/stores/workspace";

const props = defineProps<{ tab: number }>();
const connections = useConnections();
const keys = useKeys();
const layout = useLayout();
const scripts = useScripts();
const saved = useSaved();
const workspace = useWorkspace();

const tab = computed(() => workspace.tab(props.tab)!);
const profile = computed(() => connections.find(tab.value.connection));
const single = computed(() => workspace.modelOf(tab.value.connection) === "Single");
const choices = computed(() => workspace.databasesForTab(props.tab, layout.prefs.all_databases));
const shown = computed(() => tab.value.switching ?? tab.value.database ?? "");
const running = computed(() => tab.value.state.kind === "running");
/** A connection that waits to be connected again after the server was away. */
const disconnected = computed(() => !workspace.isOpen(tab.value.connection));

function choose(event: Event): void {
  const select = event.target as HTMLSelectElement;
  const wanted = select.value;
  // The store decides; the list shows what the tab is really in.
  select.value = shown.value;
  workspace.switchDatabase(props.tab, wanted);
  select.value = shown.value;
}
</script>

<template>
  <div class="toolbar">
    <strong class="connection">{{ profile?.name }}</strong>
    <template v-if="single">
      <template v-if="profile && profile.driver_kind === 'sqlite'">
        <span class="slash" aria-hidden="true">/</span>
        <span class="muted">{{ placeOf(profile) }}</span>
      </template>
    </template>
    <template v-else>
      <span class="slash" aria-hidden="true">/</span>
      <select class="databases" aria-label="Database of this tab" :value="shown" @change="choose">
        <option v-if="!shown" value="" disabled>(no database)</option>
        <option v-else-if="!choices.some((d) => d.name === shown)" :value="shown">{{ shown }}</option>
        <option v-for="d in choices" :key="d.name" :value="d.name" :disabled="!d.accessible">
          {{ d.name }}{{ !d.accessible ? "  (no access)" : d.system ? "  (system)" : "" }}
        </option>
      </select>
      <span v-if="tab.switching !== null" class="row muted"><span class="spinner" />Opening...</span>
      <span
        v-else-if="tab.session === null && !disconnected"
        class="muted"
        title="Run the query to open this database"
      >
        not open
      </span>
      <button
        v-if="workspace.canSetDefault(tab.id)"
        type="button"
        class="btn quiet"
        title="Start this connection in this database"
        @click="workspace.setDefaultDatabase(tab.id)"
      >
        Set as default
      </button>
    </template>
    <span v-if="disconnected" class="row muted">
      not connected
      <button
        type="button"
        class="btn"
        :disabled="connections.connecting.has(tab.connection)"
        @click="connections.connect(tab.connection)"
      >
        Connect
      </button>
    </span>

    <div class="actions">
      <span v-if="running" class="row muted"><span class="spinner" />Running...</span>
      <button v-if="running" type="button" class="btn" @click="workspace.cancel(tab.id)">
        <Icon name="stop" />Cancel
      </button>
      <button type="button" class="btn" :title="`Keep this query under a name (${keys.hint('save_query') ?? 'no shortcut'})`" @click="saved.saveCurrent()">
        <Icon name="save" />Save
      </button>
      <button type="button" class="btn" title="Write this SQL as a .sql file to a storage" @click="scripts.openSave()">
        Save to storage
      </button>
      <button type="button" class="btn" title="Browse a storage for .sql files" @click="scripts.openBrowser()">
        Open from storage
      </button>
      <button
        type="button"
        class="btn primary"
        :disabled="running"
        :aria-keyshortcuts="keys.aria('run_query')"
        @click="workspace.run(tab.id)"
      >
        <Icon name="play" />Run query <kbd v-if="keys.hint('run_query')" aria-hidden="true">{{ keys.hint("run_query") }}</kbd>
      </button>
    </div>
  </div>
</template>

<style scoped>
.toolbar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 8px;
  padding: 6px 10px;
  border-bottom: 1px solid var(--border);
}

.actions {
  display: flex;
  flex-wrap: wrap;
  justify-content: flex-end;
  align-items: center;
  gap: 8px;
  margin-left: auto;
}

.connection,
.muted {
  white-space: nowrap;
}

.slash {
  color: var(--text-faint);
}

.databases {
  max-width: 260px;
}

kbd {
  margin-left: 4px;
}
</style>
