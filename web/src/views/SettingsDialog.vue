<script setup lang="ts">
// Appearance, the editor and the AI, in one place. The panels and the assistant offer the same
// settings where they are used.
import type { ThemePreference } from "@protocol";
import AppDialog from "@/components/AppDialog.vue";
import { useLayout } from "@/stores/layout";
import { useStorage } from "@/stores/storage";
import { useUi } from "@/stores/ui";
import AiProvider from "./AiProvider.vue";
import InlineSettings from "./InlineSettings.vue";

const layout = useLayout();
const storage = useStorage();
const ui = useUi();

const THEMES: [ThemePreference, string][] = [
  ["System", "Follow the system"],
  ["Light", "Light"],
  ["Dark", "Dark"],
];
const SWITCHES = [
  ["explorer", "Explorer"],
  ["results", "Results panel"],
  ["side_panel", "History and AI panel"],
  ["all_databases", "List system databases and ones you may not open"],
  ["table_aliases", "Table aliases in completion"],
  ["diagnostics", "Underline unknown names"],
] as const;

function go(to: "shortcuts" | "storage"): void {
  if (to === "shortcuts") ui.dialog = "shortcuts";
  else {
    ui.dialog = null;
    storage.open();
  }
}
</script>

<template>
  <AppDialog title="Settings" width="560px" @close="ui.dialog = null">
    <section>
      <h2>Appearance</h2>
      <fieldset>
        <legend class="sr-only">Theme</legend>
        <label v-for="[value, label] in THEMES" :key="value" class="row">
          <input
            type="radio"
            name="theme"
            :checked="layout.prefs.theme === value"
            @change="layout.setTheme(value)"
          />{{ label }}
        </label>
      </fieldset>
      <label v-for="[field, label] in SWITCHES" :key="field" class="row">
        <input type="checkbox" :checked="layout.prefs[field]" @change="layout.toggle(field)" />{{ label }}
      </label>
    </section>
    <section>
      <h2>AI assistant</h2>
      <AiProvider prefix="settings" />
    </section>
    <section>
      <h2>Inline suggestions</h2>
      <InlineSettings prefix="settings-inline" />
    </section>
    <section class="row">
      <button type="button" class="btn" @click="go('shortcuts')">Keyboard shortcuts...</button>
      <button type="button" class="btn" @click="go('storage')">Storage connections...</button>
    </section>
    <template #footer>
      <button type="button" class="btn primary" autofocus @click="ui.dialog = null">Done</button>
    </template>
  </AppDialog>
</template>

<style scoped>
section {
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 8px 0;
}

section.row {
  flex-direction: row;
}

h2 {
  font-size: 13px;
}

fieldset {
  display: flex;
  gap: 14px;
  border: 0;
  padding: 0;
  margin: 0;
}
</style>
