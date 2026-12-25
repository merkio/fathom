<script setup lang="ts">
// The right column: history, or the assistant.
import { useLayout } from "@/stores/layout";
import AiPanel from "./AiPanel.vue";
import HistoryPanel from "./HistoryPanel.vue";

const layout = useLayout();
const TABS = [
  ["history", "History"],
  ["ai", "AI assistant"],
] as const;

function arrows(event: KeyboardEvent): void {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  event.preventDefault();
  layout.sideTab = layout.sideTab === "history" ? "ai" : "history";
  document.getElementById(`side-tab-${layout.sideTab}`)?.focus();
}
</script>

<template>
  <aside class="panel" aria-label="History and AI assistant">
    <div class="tabs" role="tablist" aria-label="Side panel">
      <button
        v-for="[value, label] in TABS"
        :id="`side-tab-${value}`"
        :key="value"
        type="button"
        role="tab"
        aria-controls="side-content"
        :aria-selected="layout.sideTab === value"
        :tabindex="layout.sideTab === value ? 0 : -1"
        @click="layout.sideTab = value"
        @keydown="arrows"
      >
        {{ label }}
      </button>
    </div>
    <div id="side-content" class="content" role="tabpanel" :aria-labelledby="`side-tab-${layout.sideTab}`">
      <HistoryPanel v-if="layout.sideTab === 'history'" />
      <AiPanel v-else />
    </div>
  </aside>
</template>

<style scoped>
.panel {
  display: flex;
  flex-direction: column;
  height: 100%;
  background: var(--surface);
}

.tabs {
  display: flex;
  gap: 4px;
  padding: 0 8px;
  border-bottom: 1px solid var(--border);
}

.tabs button {
  border: 0;
  border-bottom: 2px solid transparent;
  background: none;
  padding: 7px 8px;
  color: var(--text-muted);
  cursor: pointer;
}

.tabs button[aria-selected="true"] {
  color: var(--text);
  border-bottom-color: var(--accent);
}

.content {
  flex: 1;
  min-height: 0;
  overflow: auto;
  padding: 8px 10px;
}
</style>
