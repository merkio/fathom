<script setup lang="ts">
import { computed } from "vue";
import Icon from "@/components/Icon.vue";
import { copyText } from "@/lib/clipboard";
import { commandKey } from "@/lib/platform";
import { useAi } from "@/stores/ai";
import { useExport } from "@/stores/export";
import { useGrid } from "@/stores/grid";
import { useKeys } from "@/stores/keys";
import { useServer } from "@/stores/server";
import { hasPending } from "@/stores/types";
import { useWorkspace } from "@/stores/workspace";
import ResultGrid from "./ResultGrid.vue";

const props = defineProps<{ tab: number }>();
const ai = useAi();
const ex = useExport();
const grid = useGrid();
const keys = useKeys();
const server = useServer();
const workspace = useWorkspace();

const tab = computed(() => workspace.tab(props.tab)!);
const state = computed(() => tab.value.state);
const table = computed(() =>
  state.value.kind === "done" && state.value.result.columns.length ? state.value.result : null,
);
const editable = computed(() => !!table.value && !!grid.source(props.tab));
const visible = computed(() => (table.value ? grid.visibleRows(props.tab).length : 0));
const ticked = computed(() => tab.value.grid.selected.size);
const millis = computed(() => {
  if (state.value.kind !== "done") return 0;
  const { secs, nanos } = state.value.result.elapsed;
  return secs * 1000 + Math.floor(nanos / 1e6);
});
const counts = computed(() => ({
  edits: tab.value.grid.edits.size,
  deletions: tab.value.grid.deleted.size,
}));
const plural = (n: number, word: string) => `${n} ${word}${n === 1 ? "" : "s"}`;

async function copy(): Promise<void> {
  const text = grid.copySelectedText(props.tab);
  if (text !== null && (await copyText(text))) server.info("Copied the ticked rows");
}

/** Takes focus when the filter box appears. */
function focusFilter(element: unknown): void {
  const input = element as HTMLInputElement | null;
  if (input && !input.value) input.focus();
}
</script>

<template>
  <section class="results" aria-label="Results">
    <p v-if="state.kind === 'idle'" class="message muted">Run a query to see results</p>
    <div v-else-if="state.kind === 'running'" class="message row" role="status">
      <span class="spinner" />Running...
      <button type="button" class="btn" @click="workspace.cancel(tab.id)">Cancel</button>
    </div>
    <div v-else-if="state.kind === 'failed'" class="failed">
      <pre class="message error" role="alert">{{ state.error }}</pre>
      <button
        type="button"
        class="btn"
        title="Sends the query, the error and your schema (no data) to your AI provider"
        @click="ai.fixLastError()"
      >
        Fix with AI
      </button>
    </div>
    <p v-else-if="!table" class="message" role="status">
      {{ state.result.rows_affected ?? 0 }} row(s) affected in {{ millis }} ms
    </p>
    <template v-else>
      <div class="bar">
        <h2>Results</h2>
        <span class="count">{{ table.rows.length }}</span>
        <span class="time" role="status"><Icon name="check" :size="12" />{{ millis }} ms</span>
        <span class="spacer" />
        <span class="muted small">{{ ticked }} selected</span>
        <button type="button" class="btn" :disabled="!ticked" title="Copy the ticked rows" @click="copy">
          <Icon name="copy" />Copy
        </button>
        <button
          type="button"
          class="btn"
          :disabled="!ticked || !editable"
          @click="grid.editSelectedRow(tab.id)"
        >
          <Icon name="edit" />Edit
        </button>
        <button
          type="button"
          class="btn"
          :disabled="!ticked || !editable"
          :title="
            editable
              ? 'Mark the ticked rows for deletion; nothing is deleted until you apply'
              : 'Only a plain SELECT from one table with a primary key can be edited, on a connection that is not read-only'
          "
          @click="grid.stageDeleteSelected(tab.id)"
        >
          <Icon name="trash" />Delete
        </button>
        <span class="divider" aria-hidden="true" />
        <button type="button" class="btn" :aria-pressed="tab.grid.filterOpen" @click="grid.toggleFilter(tab.id)">
          <Icon name="filter" />Filter
        </button>
        <button type="button" class="btn" @click="grid.refresh(tab.id)"><Icon name="refresh" />Refresh</button>
        <button type="button" class="btn" @click="ex.openDialog()"><Icon name="save" />Export...</button>
      </div>
      <div v-if="tab.grid.filterOpen" class="filter">
        <input
          :ref="focusFilter"
          type="search"
          placeholder="Filter rows (any column)"
          aria-label="Filter rows"
          :value="tab.grid.filter"
          @input="grid.setFilter(tab.id, ($event.target as HTMLInputElement).value)"
        />
      </div>
      <ResultGrid :key="tab.id" :tab="tab.id" :result="table" />
      <footer class="footer small muted">
        <span>Showing {{ visible ? `1–${visible}` : "0" }} of {{ table.rows.length }} rows</span>
        <span v-if="table.truncated" class="truncated">
          limited: more rows exist{{ ex.canRerun() ? ", Export saves more" : ", but are not shown" }}
        </span>
        <span class="spacer" />
        <span v-if="editable">
          Double-click to edit &middot; {{ commandKey }}+C copy &middot; {{ keys.hint("stage_deletion") }} stage deletion
        </span>
        <span v-else>Double-click to view &middot; {{ commandKey }}+C copy</span>
      </footer>
      <div v-if="hasPending(tab.grid)" class="pending">
        <strong class="warn">
          &#x25CF; {{ plural(counts.edits + counts.deletions, "pending change") }}
        </strong>
        <span class="small muted">
          {{ plural(counts.edits, "edit") }} &middot; {{ plural(counts.deletions, "deletion") }} &middot; not
          applied to database
        </span>
        <span class="spacer" />
        <button type="button" class="btn quiet" @click="grid.discard(tab.id)">Discard</button>
        <button
          type="button"
          class="btn primary"
          :aria-keyshortcuts="keys.aria('review_changes')"
          @click="grid.openReview(tab.id)"
        >
          Review &amp; apply <kbd aria-hidden="true">{{ keys.hint("review_changes") }}</kbd>
        </button>
      </div>
    </template>
  </section>
</template>

<style scoped>
.results {
  display: flex;
  flex-direction: column;
  height: 100%;
  min-height: 0;
}

.message {
  padding: 10px 14px;
  margin: 0;
}

.failed {
  overflow: auto;
}

.failed .btn {
  margin: 0 14px 10px;
}

.message.error {
  color: var(--danger);
  white-space: pre-wrap;
  overflow: auto;
  font-size: 12.5px;
}

.bar {
  display: flex;
  align-items: center;
  flex-wrap: wrap;
  gap: 6px;
  padding: 5px 10px;
  border-bottom: 1px solid var(--border);
}

h2 {
  font-size: 13px;
}

.count {
  background: var(--chrome);
  border-radius: 4px;
  padding: 0 6px;
  color: var(--text-muted);
}

.time {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  color: var(--success);
}

.divider {
  width: 1px;
  height: 18px;
  background: var(--border);
}

.filter {
  padding: 5px 10px;
  border-bottom: 1px solid var(--border);
}

.filter input {
  width: 100%;
}

.footer {
  display: flex;
  gap: 12px;
  padding: 4px 10px;
  border-top: 1px solid var(--border);
  white-space: nowrap;
  overflow: hidden;
}

.truncated,
.warn {
  color: var(--warning);
}

.pending {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 7px 10px;
  border-top: 1px solid var(--border);
  background: var(--surface);
  flex-wrap: wrap;
}

kbd {
  margin-left: 4px;
  opacity: 1;
}
</style>
