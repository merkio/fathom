<script setup lang="ts">
import { computed, nextTick, watch } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { usePalette, type Item } from "@/stores/palette";

const palette = usePalette();
const state = computed(() => palette.state!);
const items = computed(() => palette.items);

/** Each section's heading is drawn above its first item. */
const starts = (item: Item, i: number) => i === 0 || items.value[i - 1]!.section !== item.section;

watch(
  () => [state.value.selected, state.value.query],
  () => void nextTick(() => document.getElementById(`palette-${state.value.selected}`)?.scrollIntoView({ block: "nearest" })),
);

function onKey(event: KeyboardEvent): void {
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    palette.move(event.key === "ArrowDown" ? 1 : -1);
  } else if (event.key === "Enter") {
    event.preventDefault();
    palette.accept();
  }
}
</script>

<template>
  <AppDialog title="Command palette" width="620px" @close="palette.close()">
    <input
      class="query"
      type="text"
      role="combobox"
      aria-expanded="true"
      aria-controls="palette-list"
      :aria-activedescendant="items.length ? `palette-${state.selected}` : undefined"
      aria-label="Search commands, tables and queries"
      placeholder="Search commands, tables and queries"
      autofocus
      autocomplete="off"
      :value="state.query"
      @input="palette.setQuery(($event.target as HTMLInputElement).value)"
      @keydown="onKey"
    />
    <ul id="palette-list" role="listbox" aria-label="Results">
      <template v-for="(item, i) in items" :key="item.id">
        <li v-if="starts(item, i)" class="section-label" role="presentation">{{ item.section }}</li>
        <li
          :id="`palette-${i}`"
          class="item"
          role="option"
          :aria-selected="i === state.selected"
          @mousemove="state.selected = i"
          @mousedown.prevent
          @click="palette.accept(item)"
        >
          <span class="text">
            <span>{{ item.title }}</span>
            <span v-if="item.subtitle" class="small sub">{{ item.subtitle }}</span>
          </span>
          <span v-if="item.toggle !== null" class="small sub">{{ item.toggle ? "on" : "off" }}</span>
          <kbd v-if="item.shortcut">{{ item.shortcut }}</kbd>
        </li>
      </template>
    </ul>
    <p v-if="!items.length" class="muted" role="status">Nothing matches.</p>
  </AppDialog>
</template>

<style scoped>
.query {
  width: 100%;
}

ul {
  list-style: none;
  margin: 8px 0;
  padding: 0;
  height: min(420px, 50vh);
  overflow: auto;
}

.section-label {
  padding: 8px 8px 2px;
}

.item {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 4px 8px;
  border-radius: 6px;
  cursor: pointer;
}

.item[aria-selected="true"] {
  background: var(--accent-soft);
}

.text {
  flex: 1;
  min-width: 0;
  display: flex;
  gap: 10px;
  align-items: baseline;
  white-space: nowrap;
  overflow: hidden;
}

.sub {
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
}

.item[aria-selected="true"] .sub {
  color: var(--text);
}
</style>
