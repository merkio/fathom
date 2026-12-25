<script setup lang="ts">
// The main screen: header, explorer, the selected tab's editor and results, the side panel,
// status, and the dialogs that are open.
import { computed, onBeforeUnmount, onMounted } from "vue";
import Splitter from "@/components/Splitter.vue";
import { useAi } from "@/stores/ai";
import { useBackup } from "@/stores/backup";
import { useConnections } from "@/stores/connections";
import { useExport } from "@/stores/export";
import { useGrid } from "@/stores/grid";
import { useJobs } from "@/stores/jobs";
import { useKeys, type Action } from "@/stores/keys";
import { useLayout } from "@/stores/layout";
import { usePalette } from "@/stores/palette";
import { useSaved } from "@/stores/saved";
import { useScripts } from "@/stores/scripts";
import { useServer } from "@/stores/server";
import { useStorage } from "@/stores/storage";
import { useUi } from "@/stores/ui";
import { useWorkspace } from "@/stores/workspace";
import AiBar from "./AiBar.vue";
import AppHeader from "./AppHeader.vue";
import BackupDialog from "./BackupDialog.vue";
import BackupHistoryDialog from "./BackupHistoryDialog.vue";
import CommandPalette from "./CommandPalette.vue";
import ConnectionDialog from "./ConnectionDialog.vue";
import DeleteConnectionDialog from "./DeleteConnectionDialog.vue";
import DeleteStorageDialog from "./DeleteStorageDialog.vue";
import Explorer from "./Explorer.vue";
import ExportDialog from "./ExportDialog.vue";
import InstancesDialog from "./InstancesDialog.vue";
import JobsDialog from "./JobsDialog.vue";
import PreviewDialog from "./PreviewDialog.vue";
import QueryToolbar from "./QueryToolbar.vue";
import RestoreDialog from "./RestoreDialog.vue";
import ResultsPanel from "./ResultsPanel.vue";
import ReviewDialog from "./ReviewDialog.vue";
import SaveDialog from "./SaveDialog.vue";
import ScriptsDialog from "./ScriptsDialog.vue";
import SettingsDialog from "./SettingsDialog.vue";
import ShortcutsDialog from "./ShortcutsDialog.vue";
import SidePanel from "./SidePanel.vue";
import SqlEditor from "./SqlEditor.vue";
import StatusBar from "./StatusBar.vue";
import StorageDialog from "./StorageDialog.vue";
import SwitchDialog from "./SwitchDialog.vue";
import TabBar from "./TabBar.vue";

const ai = useAi();
const backup = useBackup();
const connections = useConnections();
const ex = useExport();
const grid = useGrid();
const jobs = useJobs();
const keys = useKeys();
const layout = useLayout();
const palette = usePalette();
const saved = useSaved();
const scripts = useScripts();
const server = useServer();
const storage = useStorage();
const ui = useUi();
const workspace = useWorkspace();

const selected = computed(() => workspace.tab(workspace.selected));
const waiting = computed(() => (server.link.kind === "waiting" ? server.link : null));
const dialogOpen = () => !!document.querySelector("dialog[open]");

const actions: Record<Exclude<Action, "autocomplete" | "stage_deletion" | "command_palette">, () => void> = {
  run_query: () => workspace.selected !== null && workspace.run(workspace.selected),
  review_changes: () => workspace.selected !== null && grid.openReview(workspace.selected),
  save_query: () => saved.saveCurrent(),
  export_data: () => ex.openDialog(),
  focus_mode: () => layout.focusMode(),
  toggle_explorer: () => layout.toggle("explorer"),
  toggle_results: () => layout.toggle("results"),
  toggle_side_panel: () => layout.toggle("side_panel"),
  reset_layout: () => layout.resetLayout(),
  ask_ai: () => (ui.askRequested += 1),
};

/**
 * Window-wide shortcuts, seen before the editor's own keys (CodeMirror uses some of the same
 * combinations). "Show suggestions" and marking rows belong to the editor and the grid, and a
 * dialog owns the keyboard.
 */
function onKey(event: KeyboardEvent): void {
  const action = keys.actionOf(event);
  if (action === null || action === "autocomplete" || action === "stage_deletion") return;
  // The palette comes over any dialog, as in the presenter.
  if (action === "command_palette") {
    event.preventDefault();
    event.stopPropagation();
    if (palette.state) palette.close();
    else palette.open();
    return;
  }
  if (dialogOpen()) {
    // The browser's own meaning (saving the page) is never wanted.
    if (action === "save_query") event.preventDefault();
    return;
  }
  event.preventDefault();
  event.stopPropagation();
  actions[action]();
}

onMounted(() => window.addEventListener("keydown", onKey, true));
onBeforeUnmount(() => window.removeEventListener("keydown", onKey, true));
</script>

<template>
  <div class="workbench">
    <AppHeader />
    <div v-if="waiting" class="lost" role="alert">
      <span class="spinner" aria-hidden="true" />
      {{ waiting.reason }} Reconnecting; nothing will be run again.
    </div>
    <div class="middle">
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
            <AiBar />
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
          label="Resize the side panel"
          reverse
          :value="ui.sizes.side"
          :min="220"
          :max="600"
          @change="ui.resize('side', $event)"
        />
      </main>
      <div v-if="layout.prefs.side_panel" class="side" :style="{ width: `${ui.sizes.side}px` }">
        <SidePanel />
      </div>
    </div>
    <StatusBar />
    <!-- In the order they may open over each other. -->
    <ConnectionDialog v-if="connections.form" />
    <DeleteConnectionDialog v-if="connections.deleting !== null" />
    <InstancesDialog v-if="layout.instances" />
    <SaveDialog v-if="saved.dialog" />
    <SwitchDialog v-if="workspace.confirmSwitch" />
    <ReviewDialog v-if="selected?.grid.reviewOpen" :key="selected.id" :tab="selected.id" />
    <ExportDialog v-if="ex.dialogOpen" />
    <ScriptsDialog v-if="scripts.dialog" />
    <BackupDialog v-if="backup.backup" />
    <RestoreDialog v-if="backup.restore" />
    <BackupHistoryDialog v-if="backup.history" />
    <JobsDialog v-if="jobs.open" />
    <PreviewDialog v-if="ai.preview" />
    <SettingsDialog v-if="ui.dialog === 'settings'" />
    <ShortcutsDialog v-if="ui.dialog === 'shortcuts'" />
    <!-- Over the dialogs that send the user here. -->
    <StorageDialog v-if="storage.dialog" />
    <DeleteStorageDialog v-if="storage.deleting !== null" />
    <CommandPalette v-if="palette.state" />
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
