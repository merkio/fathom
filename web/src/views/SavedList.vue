<script setup lang="ts">
import Icon from "@/components/Icon.vue";
import { useKeys } from "@/stores/keys";
import { useSaved } from "@/stores/saved";
import { useWorkspace } from "@/stores/workspace";

const keys = useKeys();
const saved = useSaved();
const workspace = useWorkspace();
const openHere = (id: string) => workspace.tabs.some((t) => t.saved === id);
</script>

<template>
  <section class="saved" aria-labelledby="saved-heading">
    <h2 id="saved-heading" class="section-label">Saved queries</h2>
    <p v-if="!saved.list.length" class="muted small">Press {{ keys.hint("save_query") }} to keep a query</p>
    <ul v-else>
      <li v-for="q in saved.list" :key="q.id">
        <template v-if="saved.confirmDelete === q.id">
          <span class="danger name">Delete `{{ q.name }}`?</span>
          <button type="button" class="btn" @click="saved.confirmDeletion()">Delete</button>
          <button type="button" class="btn" @click="saved.cancelDelete()">Keep</button>
        </template>
        <template v-else>
          <button
            type="button"
            class="name open"
            :class="{ here: openHere(q.id) }"
            :title="q.text.split('\n')[0]"
            @click="saved.openSaved(q.id)"
          >
            {{ q.name }}
          </button>
          <button
            type="button"
            class="btn quiet icon"
            :aria-label="`Delete saved query ${q.name}`"
            title="Delete this saved query"
            @click="saved.requestDelete(q.id)"
          >
            <Icon name="close" :size="11" />
          </button>
        </template>
      </li>
    </ul>
  </section>
</template>

<style scoped>
.saved {
  border-top: 1px solid var(--border);
  padding: 8px 10px;
  flex: none;
}

h2 {
  margin-bottom: 4px;
}

ul {
  list-style: none;
  margin: 0;
  padding: 0;
  max-height: 160px;
  overflow: auto;
}

li {
  display: flex;
  align-items: center;
  gap: 4px;
}

.name {
  flex: 1;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}

.open {
  border: 0;
  background: none;
  text-align: left;
  padding: 3px 4px;
  border-radius: 5px;
  cursor: pointer;
}

.open:hover {
  background: var(--chrome);
}

.open.here {
  color: var(--accent-text);
}
</style>
