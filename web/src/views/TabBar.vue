<script setup lang="ts">
import { computed, nextTick, ref } from "vue";
import Icon from "@/components/Icon.vue";
import { useSaved } from "@/stores/saved";
import { useWorkspace } from "@/stores/workspace";

const workspace = useWorkspace();
const saved = useSaved();
const list = ref<HTMLElement | null>(null);

const tabs = computed(() =>
  workspace.tabs.map((t) => ({
    id: t.id,
    title: t.title,
    running: t.state.kind === "running",
    dirty: saved.isDirty(t.id),
    selected: t.id === workspace.selected,
  })),
);

function focus(id: number): void {
  void nextTick(() => list.value?.querySelector<HTMLElement>(`#tab-${id}`)?.focus());
}

function choose(id: number): void {
  workspace.select(id);
  focus(id);
}

function close(id: number): void {
  workspace.closeTab(id);
  if (workspace.selected !== null) focus(workspace.selected);
}

function onKey(event: KeyboardEvent, index: number): void {
  const all = tabs.value;
  const at: Record<string, number> = {
    ArrowRight: (index + 1) % all.length,
    ArrowLeft: (index - 1 + all.length) % all.length,
    Home: 0,
    End: all.length - 1,
  };
  if (event.key in at) {
    event.preventDefault();
    choose(all[at[event.key]!]!.id);
  } else if (event.key === "Delete") {
    event.preventDefault();
    close(all[index]!.id);
  }
}
</script>

<template>
  <div class="bar">
    <div ref="list" class="tabs" role="tablist" aria-label="Query tabs">
      <button
        v-for="(t, index) in tabs"
        :id="`tab-${t.id}`"
        :key="t.id"
        type="button"
        role="tab"
        class="tab"
        :class="{ selected: t.selected }"
        :aria-selected="t.selected"
        :aria-controls="'query-panel'"
        :tabindex="t.selected ? 0 : -1"
        aria-keyshortcuts="Delete"
        @click="choose(t.id)"
        @keydown="onKey($event, index)"
        @auxclick.middle="close(t.id)"
      >
        <span class="glyph" aria-hidden="true">&lt;/&gt;</span>
        <span v-if="t.dirty" class="dirty" title="Unsaved changes">&#x25CF;<span class="sr-only">unsaved</span></span>
        <span class="title">{{ t.title }}</span>
        <span v-if="t.running" class="spinner" title="Running"><span class="sr-only">running</span></span>
        <span class="close" aria-hidden="true" title="Close tab" @click.stop="close(t.id)">
          <Icon name="close" :size="11" />
        </span>
      </button>
    </div>
    <button
      v-if="workspace.open.length"
      type="button"
      class="btn quiet icon"
      aria-label="New query tab"
      title="New query tab"
      @click="workspace.newQuery()"
    >
      <Icon name="plus" />
    </button>
  </div>
</template>

<style scoped>
.bar {
  display: flex;
  align-items: stretch;
  gap: 4px;
  padding: 0 8px;
  border-bottom: 1px solid var(--border);
  background: var(--surface);
  min-height: 34px;
}

.bar > .btn {
  align-self: center;
}

.tabs {
  display: flex;
  overflow-x: auto;
  scrollbar-width: thin;
  min-width: 0;
}

.tab {
  display: flex;
  align-items: center;
  gap: 6px;
  border: 0;
  border-bottom: 2px solid transparent;
  background: none;
  padding: 0 6px 0 10px;
  color: var(--text-muted);
  cursor: pointer;
  white-space: nowrap;
}

.tab.selected {
  color: var(--text);
  border-bottom-color: var(--accent);
  background: var(--bg);
}

.glyph {
  font: 11px "JetBrains Mono", monospace;
  color: var(--text-faint);
}

.selected .glyph,
.dirty {
  color: var(--accent-text);
}

.close {
  display: inline-flex;
  padding: 3px;
  border-radius: 4px;
}

.close:hover {
  background: var(--border);
}
</style>
