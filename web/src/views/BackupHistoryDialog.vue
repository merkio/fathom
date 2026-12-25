<script setup lang="ts">
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { age, sizeLabel } from "@/lib/format";
import { CONTENT_LABELS, useBackup } from "@/stores/backup";
import { useConnections } from "@/stores/connections";

const backup = useBackup();
const connections = useConnections();
const history = computed(() => backup.history!);
const connectionName = (id: string) => connections.find(id)?.name ?? "(deleted connection)";
const ago = (secs: number) => age(Math.max(0, Math.floor(Date.now() / 1000) - secs));
</script>

<template>
  <AppDialog title="Backup history" width="680px" @close="backup.closeHistory()">
    <template #subtitle>
      <p class="muted">Made through this server. Backups themselves are listed under Restore.</p>
    </template>
    <p v-if="history.kind === 'loading'" class="row muted" role="status"><span class="spinner" />Loading...</p>
    <p v-else-if="history.kind === 'failed'" class="danger" role="alert">{{ history.error }}</p>
    <p v-else-if="!history.value.length" class="muted">No backups yet.</p>
    <ul v-else tabindex="0" aria-label="Backups made">
      <li v-for="(r, i) in history.value" :key="i">
        <strong>{{ connectionName(r.connection_id) }} / {{ r.database }}</strong>
        <span class="small muted when">{{ ago(r.started_at.secs_since_epoch) }}</span>
        <p v-if="r.error === null" class="small muted">
          {{ CONTENT_LABELS[r.content] }}, {{ sizeLabel(Number(r.size)) }} to {{ r.destination }}: {{ r.path }}
        </p>
        <p v-else class="small danger">Failed: {{ r.error }}</p>
      </li>
    </ul>
    <template #footer>
      <button type="button" class="btn primary" autofocus @click="backup.closeHistory()">Close</button>
    </template>
  </AppDialog>
</template>

<style scoped>
.when {
  margin-left: 8px;
}

ul {
  list-style: none;
  margin: 0;
  padding: 0;
  max-height: 360px;
  overflow: auto;
}

li {
  border-bottom: 1px solid var(--border);
  padding: 6px 0;
  overflow-wrap: anywhere;
}
</style>
