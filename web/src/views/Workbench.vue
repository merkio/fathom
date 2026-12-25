<script setup lang="ts">
// The main screen: header, explorer, the selected tab's editor and results, history, status.
import { computed, onBeforeUnmount, onMounted } from "vue";
import Splitter from "@/components/Splitter.vue";
import { hasCommand } from "@/lib/platform";
import { useConnections } from "@/stores/connections";
import { useGrid } from "@/stores/grid";
import { useLayout } from "@/stores/layout";
import { useSaved } from "@/stores/saved";
import { useServer } from "@/stores/server";
import { useUi } from "@/stores/ui";
import { useWorkspace } from "@/stores/workspace";
import AppHeader from "./AppHeader.vue";
import ConnectionDialog from "./ConnectionDialog.vue";
import Explorer from "./Explorer.vue";
import HistoryPanel from "./HistoryPanel.vue";
import InstancesDialog from "./InstancesDialog.vue";
import QueryToolbar from "./QueryToolbar.vue";
import ResultsPanel from "./ResultsPanel.vue";
import ReviewDialog from "./ReviewDialog.vue";
import SaveDialog from "./SaveDialog.vue";
import SqlEditor from "./SqlEditor.vue";
import StatusBar from "./StatusBar.vue";
import SwitchDialog from "./SwitchDialog.vue";
import TabBar from "./TabBar.vue";

const connections = useConnections();
const grid = useGrid();
const layout = useLayout();
const saved = useSaved();
const server = useServer();
const ui = useUi();
const workspace = useWorkspace();

const selected = computed(() => workspace.tab(workspace.selected));
const dialogOpen = computed(
  () => !!(connections.form || layout.instances || saved.dialog || selected.value?.grid.reviewOpen),
);
const waiting = computed(() => (server.link.kind === "waiting" ? server.link : null));

/** Window-wide keys. The editor handles Run itself while it has the keyboard. */
function onKey(event: KeyboardEvent): void {
  if (!hasCommand(event) || event.altKey) return;
  const key = event.key.toLowerCase();
  if (key === "s" && !event.shiftKey) {
    event.preventDefault();
    if (!dialogOpen.value) saved.saveCurrent();
  } else if (key === "enter" && !dialogOpen.value && workspace.selected !== null) {
    if (event.shiftKey) {
      event.preventDefault();
      grid.openReview(workspace.selected);
    } else if (!event.defaultPrevented) {
      event.preventDefault();
      workspace.run(workspace.selected);
    }
  }
}

onMounted(() => window.addEventListener("keydown", onKey));
onBeforeUnmount(() => window.removeEventListener("keydown", onKey));
</script>

<template>
  <div class="workbench">
    <AppHeader />
    <div v-if="waiting" class="lost" role="alert">
      <span class="spinner" aria-hidden="true" />
      {{ waiting.reason }} Reconnecting; nothing will be run again.
    </div>
    <div class="middle" :inert="!!waiting">
      <div v-if="layout.prefs.explorer" class="side" :style="{ width: `${ui.sizes.explorer}px` }">
        <Explorer />
      </div>
      <main>
        <Splitter
          v-if="layout.prefs.explorer"
          orientation="vertical"
          label="Resize the explorer"
          :value="ui.sizes.explorer"
          :min="200"
          :max="520"
          @change="ui.resize('explorer', $event)"
        />
        <div class="content">
          <TabBar />
          <div v-if="selected" id="query-panel" class="query" role="tabpanel" :aria-labelledby="`tab-${selected.id}`">
            <QueryToolbar :tab="selected.id" />
            <div class="editor"><SqlEditor :tab="selected.id" /></div>
            <template v-if="layout.prefs.results">
              <Splitter
                orientation="horizontal"
                label="Resize the results"
                reverse
                :value="ui.sizes.results"
                :min="120"
                :max="900"
                @change="ui.resize('results', $event)"
              />
              <div class="results" :style="{ height: `${ui.sizes.results}px` }">
                <ResultsPanel :tab="selected.id" />
              </div>
            </template>
          </div>
          <p v-else class="empty muted">Open a connection to start writing queries</p>
        </div>
        <Splitter
          v-if="layout.prefs.side_panel"
          orientation="vertical"
          label="Resize the history panel"
          reverse
          :value="ui.sizes.side"
          :min="220"
          :max="600"
          @change="ui.resize('side', $event)"
        />
      </main>
      <div v-if="layout.prefs.side_panel" class="side" :style="{ width: `${ui.sizes.side}px` }">
        <HistoryPanel />
      </div>
    </div>
    <StatusBar />
    <ConnectionDialog v-if="connections.form" />
    <InstancesDialog v-if="layout.instances" />
    <SaveDialog v-if="saved.dialog" />
    <SwitchDialog v-if="workspace.confirmSwitch" />
    <ReviewDialog v-if="selected?.grid.reviewOpen" :key="selected.id" :tab="selected.id" />
  </div>
</template>

<style scoped>
.workbench {
  display: flex;
  flex-direction: column;
  height: 100%;
}

.lost {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 12px;
  background: var(--warning-soft);
  color: var(--warning);
  border-bottom: 1px solid var(--border);
}

.middle {
  display: flex;
  flex: 1;
  min-height: 0;
}

.side {
  flex: none;
  min-height: 0;
}

main {
  flex: 1;
  min-width: 0;
  display: flex;
}

.content {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;
}

.query {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-height: 0;
}

.editor {
  flex: 1;
  min-height: 80px;
}

.results {
  flex: 0 1 auto;
  min-height: 100px;
  overflow: hidden;
}

.empty {
  text-align: center;
  padding-top: 32px;
}
</style>
