<script setup lang="ts">
import type { BackupContent } from "@protocol";
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { kindLabel } from "@/lib/format";
import { canChooseTables, CONTENT_LABELS, pickedDatabases, useBackup } from "@/stores/backup";
import { useConnections } from "@/stores/connections";
import { useStorage } from "@/stores/storage";

const backup = useBackup();
const storage = useStorage();
const connections = useConnections();

const dialog = computed(() => backup.backup!);
const server = computed(() => connections.find(dialog.value.connection)?.name ?? "");
const options = computed(() => (dialog.value.options.kind === "ready" ? dialog.value.options.value : null));
const picked = computed(() => pickedDatabases(dialog.value).length);
const contents = computed(() =>
  (["full", "schema_only", "data_only"] as BackupContent[]).filter((c) =>
    options.value?.capabilities.contents.includes(c),
  ),
);
</script>

<template>
  <AppDialog title="Back up databases" width="580px" @close="backup.closeBackup()">
    <template #subtitle>
      <p class="muted">From {{ server }}</p>
    </template>
    <form id="backup-form" class="fields" @submit.prevent="backup.startBackup()">
      <fieldset class="list">
        <legend>Databases</legend>
        <label v-for="d in dialog.databases" :key="d.name" class="row">
          <input type="checkbox" :checked="d.picked" @change="backup.toggleDatabase(d.name)" />{{ d.name }}
        </label>
      </fieldset>

      <p v-if="dialog.options.kind === 'loading'" class="row muted" role="status">
        <span class="spinner" />Asking the server...
      </p>
      <p v-else-if="dialog.options.kind === 'failed'" class="danger text" role="alert">
        {{ dialog.options.error }}
      </p>
      <template v-else-if="options">
        <fieldset v-if="contents.length > 1">
          <legend>Contents</legend>
          <label v-for="c in contents" :key="c" class="row">
            <input v-model="dialog.content" type="radio" name="content" :value="c" />{{ CONTENT_LABELS[c] }}
          </label>
        </fieldset>
        <fieldset v-if="options.capabilities.formats.length > 1">
          <legend>Format</legend>
          <label v-for="f in options.capabilities.formats" :key="f.id" class="row">
            <input v-model="dialog.format" type="radio" name="dump-format" :value="f.id" />{{ f.label }}
          </label>
        </fieldset>
        <template v-if="canChooseTables(dialog)">
          <label class="row">
            <input v-model="dialog.chooseTables" type="checkbox" />Only chosen tables
          </label>
          <fieldset v-if="dialog.chooseTables" class="list">
            <legend class="sr-only">Tables</legend>
            <label v-for="t in options.tables" :key="`${t.schema}.${t.name}`" class="row">
              <input type="checkbox" :checked="backup.hasTable(t)" @change="backup.toggleTable(t)" />{{
                t.schema
              }}.{{ t.name }}
            </label>
          </fieldset>
        </template>
        <p v-for="note in options.capabilities.notes" :key="note" class="small muted">{{ note }}</p>
      </template>

      <div class="field">
        <label for="backup-storage">To</label>
        <div class="row">
          <select id="backup-storage" v-model="dialog.destination" class="grow">
            <option v-if="!storage.destinations.length" :value="null">No storage connections yet</option>
            <option v-for="d in storage.destinations" :key="d.name" :value="d.name">
              {{ d.name }} ({{ kindLabel(d.kind) }})
            </option>
          </select>
          <button type="button" class="btn" @click="storage.open()">Manage connections...</button>
        </div>
      </div>
      <div class="field">
        <label for="backup-folder">Folder path</label>
        <input id="backup-folder" v-model="dialog.folder" autocomplete="off" placeholder="Optional, e.g. backups/" />
        <p class="small muted">Each database goes to &lt;folder&gt;/&lt;connection&gt;/&lt;database&gt;/&lt;UTC time&gt;/.</p>
      </div>
      <p class="small warn">
        Fathom does not encrypt backups: protect the storage (S3 can encrypt on the server).
      </p>
      <p v-if="dialog.error" class="danger" role="alert">{{ dialog.error }}</p>
    </form>
    <template #footer>
      <button type="button" class="btn" @click="backup.closeBackup()">Cancel</button>
      <button type="submit" form="backup-form" class="btn primary" :disabled="!picked">
        {{ picked > 1 ? `Back up ${picked} databases` : "Back up" }}
      </button>
    </template>
  </AppDialog>
</template>

<style scoped>
.fields {
  display: flex;
  flex-direction: column;
  gap: 10px;
}

.grow {
  flex: 1;
  min-width: 0;
}

fieldset {
  display: flex;
  flex-wrap: wrap;
  gap: 14px;
  border: 0;
  padding: 0;
  margin: 0;
}

fieldset.list {
  flex-direction: column;
  flex-wrap: nowrap;
  gap: 4px;
  max-height: 148px;
  overflow: auto;
}

legend {
  font-size: 12px;
  color: var(--text-muted);
  padding: 0;
  margin-bottom: 3px;
}

.text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.warn {
  color: var(--warning);
}
</style>
