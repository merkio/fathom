<script setup lang="ts">
import { useWorkspace } from "@/stores/workspace";

const workspace = useWorkspace();
const when = (secs: number) => new Date(secs * 1000).toLocaleString();
</script>

<template>
  <div class="history">
    <h2 class="sr-only">History</h2>
    <p v-if="!workspace.history.length" class="muted">No queries yet</p>
    <ul v-else>
      <li v-for="(entry, i) in workspace.history" :key="i">
        <button
          type="button"
          :class="{ failed: !entry.succeeded }"
          :title="`${entry.text}\n\n${entry.elapsed.secs * 1000 + Math.floor(entry.elapsed.nanos / 1e6)} ms, ${when(entry.executed_at.secs_since_epoch)}${entry.succeeded ? '' : ', failed'}`"
          @click="workspace.useHistory(i)"
        >
          {{ entry.text.split("\n")[0] }}
          <span v-if="!entry.succeeded" class="sr-only">(failed)</span>
        </button>
      </li>
    </ul>
  </div>
</template>

<style scoped>
ul {
  list-style: none;
  margin: 0;
  padding: 0;
}

button {
  display: block;
  width: 100%;
  text-align: left;
  border: 0;
  border-radius: 5px;
  background: none;
  padding: 3px 6px;
  cursor: pointer;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  font-family: "JetBrains Mono", monospace;
  font-size: 12px;
}

button:hover {
  background: var(--chrome);
}

.failed {
  color: var(--danger);
}
</style>
