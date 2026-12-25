<script setup lang="ts">
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import Icon from "@/components/Icon.vue";
import { useConnections } from "@/stores/connections";
import { useGrid } from "@/stores/grid";
import { useServer } from "@/stores/server";
import { useWorkspace } from "@/stores/workspace";

const props = defineProps<{ tab: number }>();
const connections = useConnections();
const grid = useGrid();
const server = useServer();
const workspace = useWorkspace();

const tab = computed(() => workspace.tab(props.tab)!);
const lines = computed(() => grid.reviewLines(props.tab));
const source = computed(() => grid.source(props.tab));
const applying = computed(() => tab.value.grid.applying);
const deletions = computed(() => lines.value.filter((l) => l.kind === "delete").length);
const atomic = computed(() => grid.appliesAtomically(props.tab));
const place = computed(() => {
  const name = connections.find(tab.value.connection)?.name ?? "";
  return tab.value.database ? `${name} / ${tab.value.database}` : name;
});
const changes = computed(() => `${lines.value.length} change${lines.value.length === 1 ? "" : "s"}`);
</script>

<template>
  <AppDialog title="Review changes" width="740px" :closable="!applying" @close="grid.closeReview(tab.id)">
    <template #subtitle>
      <p class="muted">{{ changes }} to {{ source?.schema }}.{{ source?.table }}</p>
    </template>
    <p class="place">{{ place }}</p>
    <table>
      <thead>
        <tr>
          <th scope="col">Operation</th>
          <th scope="col">Row</th>
          <th scope="col">Change</th>
          <th scope="col"><span class="sr-only">Take back</span></th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="line in lines" :key="line.index">
          <td :class="line.kind">{{ line.kind === "update" ? "Update" : "Delete" }}</td>
          <td class="muted">{{ line.row }}</td>
          <td>
            <template v-if="line.kind === 'update'">
              <div v-for="[column, old, next] in line.columns" :key="column">
                <strong>{{ column }}</strong>
                <div class="change">
                  <del class="muted">{{ old }}</del>
                  <span aria-label="becomes">&#x2192;</span>
                  <ins>{{ next }}</ins>
                </div>
              </div>
            </template>
            <strong v-else>{{ line.label }}</strong>
          </td>
          <td>
            <button
              type="button"
              class="btn quiet icon"
              :aria-label="`Take back the change to row ${line.row}`"
              title="Take this change back"
              :disabled="applying"
              @click="grid.unstageRow(tab.id, line.index)"
            >
              <Icon name="close" :size="11" />
            </button>
          </td>
        </tr>
      </tbody>
    </table>
    <div class="note">
      <strong v-if="deletions">
        {{ deletions }} row{{ deletions === 1 ? "" : "s" }} will be permanently deleted.
      </strong>
      <p v-if="atomic" class="small">
        All changes run in one transaction. If any change fails, none are applied. Inside a transaction you
        opened yourself they become part of it and stay uncommitted.
      </p>
      <p v-else class="small">
        This database has no transactions: changes are applied one by one, and a failure leaves the earlier
        ones applied.
      </p>
    </div>
    <p v-if="server.status?.kind === 'error'" class="danger error" role="alert">{{ server.status.text }}</p>
    <template #footer>
      <span class="small muted">Nothing has been applied yet.</span>
      <span class="spacer" />
      <span v-if="applying" class="spinner" role="status"><span class="sr-only">Applying</span></span>
      <button type="button" class="btn" :disabled="applying" @click="grid.closeReview(tab.id)">Cancel</button>
      <button type="button" class="btn primary" :disabled="applying" @click="grid.apply(tab.id)">
        Apply {{ changes }}
      </button>
    </template>
  </AppDialog>
</template>

<style scoped>
.place {
  font-weight: 600;
  background: var(--surface);
  border-radius: 6px;
  padding: 8px 12px;
  margin: 4px 0 8px;
}

table {
  width: 100%;
  border-collapse: collapse;
}

th {
  text-align: left;
  font-size: 10.5px;
  text-transform: uppercase;
  color: var(--text-muted);
}

th:first-child {
  width: 90px;
}

th:nth-child(2) {
  width: 120px;
}

th:last-child {
  width: 36px;
}

th,
td {
  padding: 5px 8px;
  border-bottom: 1px solid var(--border);
  vertical-align: top;
  overflow-wrap: anywhere;
}

td.update {
  color: var(--warning);
}

td.delete {
  color: var(--danger);
}

.change {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
}

ins {
  color: var(--success);
  text-decoration: none;
  white-space: pre-wrap;
}

del {
  white-space: pre-wrap;
}

.note {
  margin: 10px 0 0;
  background: var(--warning-soft);
  color: var(--warning);
  border-radius: 6px;
  padding: 8px 12px;
}

.error {
  margin-top: 8px;
  white-space: pre-wrap;
}
</style>
