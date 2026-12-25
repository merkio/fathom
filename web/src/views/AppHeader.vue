<script setup lang="ts">
import type { ThemePreference } from "@protocol";
import Popover from "primevue/popover";
import { computed, ref } from "vue";
import Icon from "@/components/Icon.vue";
import { useBackup } from "@/stores/backup";
import { useConnections } from "@/stores/connections";
import { useJobs } from "@/stores/jobs";
import { useKeys } from "@/stores/keys";
import { usePalette } from "@/stores/palette";
import { useUi } from "@/stores/ui";
import { useLayout } from "@/stores/layout";
import { useWorkspace } from "@/stores/workspace";

const backup = useBackup();
const connections = useConnections();
const jobs = useJobs();
const keys = useKeys();
const palette = usePalette();
const ui = useUi();
const layout = useLayout();
const workspace = useWorkspace();

const crumb = computed(() => {
  const t = workspace.selectedTab();
  if (!t) return "";
  const name = connections.find(t.connection)?.name ?? "";
  return [name, t.database, t.title].filter(Boolean).join(" / ");
});

const themes: Record<ThemePreference, [ThemePreference, "system" | "sun" | "moon", string]> = {
  System: ["Light", "system", "Theme: follows the system"],
  Light: ["Dark", "sun", "Theme: light"],
  Dark: ["System", "moon", "Theme: dark"],
};
const theme = computed(() => themes[layout.prefs.theme]);

const popover = ref<InstanceType<typeof Popover> | null>(null);
const open = ref(false);

const PANELS = [
  ["explorer", "Explorer"],
  ["results", "Results panel"],
  ["side_panel", "History panel"],
] as const;
function fromMenu(run: () => void): void {
  popover.value?.hide();
  run();
}

const EDITOR = [
  ["table_aliases", "Table aliases in completion"],
  ["diagnostics", "Underline unknown names"],
] as const;
</script>

<template>
  <header class="header">
    <img src="/favicon.svg" alt="" width="18" height="18" />
    <h1>Fathom</h1>
    <span class="crumb muted">{{ crumb }}</span>
    <button
      type="button"
      class="btn quiet"
      aria-haspopup="dialog"
      :aria-expanded="open"
      @click="popover?.toggle($event)"
    >
      <Icon name="layout" />Layout
    </button>
    <Popover ref="popover" aria-label="Layout" append-to="#overlays" @show="open = true" @hide="open = false">
      <div class="menu">
        <label v-for="[field, label] in PANELS" :key="field" class="row">
          <input type="checkbox" :checked="layout.prefs[field]" @change="layout.toggle(field)" />
          {{ label }}
        </label>
        <hr />
        <label v-for="[field, label] in EDITOR" :key="field" class="row">
          <input type="checkbox" :checked="layout.prefs[field]" @change="layout.toggle(field)" />
          {{ label }}
        </label>
        <hr />
        <button type="button" class="btn quiet" @click="layout.resetLayout()">Reset layout</button>
        <hr />
        <button type="button" class="btn quiet" @click="fromMenu(() => backup.openHistory())">Backup history</button>
        <button type="button" class="btn quiet" @click="fromMenu(() => (ui.dialog = 'shortcuts'))">
          Keyboard shortcuts
        </button>
        <button type="button" class="btn quiet" @click="fromMenu(() => (ui.dialog = 'settings'))">Settings</button>
      </div>
    </Popover>
    <button v-if="jobs.list.length" type="button" class="btn quiet" @click="jobs.open = true">
      <span v-if="jobs.active" class="spinner" aria-hidden="true" />
      {{ jobs.active ? `${jobs.active} running` : "Jobs" }}
    </button>
    <button
      type="button"
      class="btn"
      :aria-keyshortcuts="keys.aria('command_palette')"
      title="Search commands, tables and queries"
      @click="palette.open()"
    >
      <Icon name="search" /><span class="sr-only">Command palette </span><kbd>{{ keys.hint("command_palette") }}</kbd>
    </button>
    <button
      type="button"
      class="btn quiet icon"
      :aria-label="`${theme[2]} (change)`"
      :title="`${theme[2]} (click to change)`"
      @click="layout.setTheme(theme[0])"
    >
      <Icon :name="theme[1]" :size="16" />
    </button>
  </header>
</template>

<style scoped>
.header {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 0 12px;
  height: 42px;
  flex: none;
  background: var(--chrome);
  border-bottom: 1px solid var(--border);
}

h1 {
  font-size: 14px;
}

.crumb {
  flex: 1;
  text-align: center;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.menu {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 6px 8px;
  min-width: 220px;
}

hr {
  width: 100%;
  border: 0;
  border-top: 1px solid var(--border);
  margin: 0;
}
</style>
