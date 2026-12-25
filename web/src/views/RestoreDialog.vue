<script setup lang="ts">
// The backups on a storage, where to restore one, the review, and deleting. What may be
// started is the backup store's rule; the server checks all of it again.
import type { Manifest, RestoreMode } from "@protocol";
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { kindLabel, sizeLabel } from "@/lib/format";
import { CONTENT_LABELS, restoreReady, useBackup } from "@/stores/backup";
import { useConnections } from "@/stores/connections";
import { useStorage } from "@/stores/storage";
import { useWorkspace } from "@/stores/workspace";

const backup = useBackup();
const storage = useStorage();
const connections = useConnections();
const workspace = useWorkspace();

const dialog = computed(() => backup.restore!);
const list = computed(() => (dialog.value.list.kind === "ready" ? dialog.value.list.value : null));
const check = computed(() => (dialog.value.check?.kind === "ready" ? dialog.value.check.value : null));
const file = computed(
  () => dialog.value.connection !== null && workspace.modelOf(dialog.value.connection) === "Single",
);
const describe = (m: Manifest) =>
  `${m.created_at}   ${m.database}   ${m.engine} ${m.server_version}   ${CONTENT_LABELS[m.content]}   ${sizeLabel(Number(m.size))}`;

const value = (event: Event) => (event.target as HTMLInputElement | HTMLSelectElement).value;

function submit(): void {
  if (check.value) backup.startRestore();
  else backup.review();
}
</script>

<template>
  <AppDialog title="Restore a backup" width="760px" :back="backup.backRestore" @close="backup.closeRestore()">
    <template #subtitle>
      <p class="muted">Backups are found by their manifests in the storage.</p>
    </template>
    <form id="restore-form" class="fields" @submit.prevent="submit">
      <div class="field">
        <label for="restore-storage">Storage</label>
        <div class="row">
          <select
            id="restore-storage"
            class="grow"
            :value="dialog.destination ?? ''"
            @change="backup.chooseStorage(value($event))"
          >
            <option v-if="!storage.destinations.length" value="">No storage connections yet</option>
            <option v-for="d in storage.destinations" :key="d.name" :value="d.name">
              {{ d.name }} ({{ kindLabel(d.kind) }})
            </option>
          </select>
          <button type="button" class="btn" @click="backup.refreshBackups()">Refresh</button>
          <button type="button" class="btn" @click="storage.open()">Manage connections...</button>
        </div>
      </div>

      <p v-if="dialog.list.kind === 'loading'" class="row muted" role="status">
        <span class="spinner" />Reading the manifests...
      </p>
      <p v-else-if="dialog.list.kind === 'failed'" class="danger text" role="alert">{{ dialog.list.error }}</p>
      <template v-else-if="list">
        <p v-if="!list.entries.length" class="muted">There are no backups here yet.</p>
        <p v-if="list.truncated" class="small warn">Not every file was looked at.</p>
        <fieldset v-if="list.entries.length" class="backups">
          <legend class="sr-only">Backups</legend>
          <label v-for="e in list.entries" :key="e.path" class="row" :title="e.path">
            <input
              type="radio"
              name="backup"
              :checked="dialog.selected === e.path"
              @change="backup.selectBackup(e.path)"
            />
            <span v-if="'Ok' in e.manifest" class="entry">{{ describe(e.manifest.Ok) }}</span>
            <span v-else class="entry danger">{{ e.path }}: {{ e.manifest.Err }}</span>
          </label>
        </fieldset>
      </template>

      <div class="field">
        <label for="restore-connection">Restore into</label>
        <select
          id="restore-connection"
          :value="dialog.connection ?? ''"
          @change="backup.editRestore({ connection: value($event) })"
        >
          <option v-if="dialog.connection === null" value="">Choose a connection...</option>
          <option v-for="c in connections.list" :key="c.id" :value="c.id">{{ c.name }}</option>
        </select>
      </div>
      <fieldset>
        <legend class="sr-only">Kind of target</legend>
        <label
          v-for="[mode, name] in [
            ['NewDatabase', 'A new database'],
            ['Existing', 'An existing database'],
          ] as [RestoreMode, string][]"
          :key="mode"
          class="row"
        >
          <input
            type="radio"
            name="mode"
            :checked="dialog.mode === mode"
            @change="backup.editRestore({ mode })"
          />{{ name }}
        </label>
      </fieldset>
      <div class="field">
        <label for="restore-database">{{ file ? "Full path of the database file" : "Database name" }}</label>
        <input
          id="restore-database"
          autocomplete="off"
          :value="dialog.database"
          @input="backup.editRestore({ database: value($event) })"
        />
      </div>

      <p v-if="dialog.check === null" class="small warn">
        Restoring runs the SQL stored in the backup. Only restore backups you trust.
      </p>
      <p v-else-if="dialog.check.kind === 'loading'" class="row muted" role="status">
        <span class="spinner" />Looking at the server...
      </p>
      <p v-else-if="dialog.check.kind === 'failed'" class="danger text" role="alert">{{ dialog.check.error }}</p>
      <div v-else-if="check" class="review">
        <p v-for="w in check.warnings" :key="w" class="small warn text">{{ w }}</p>
        <p v-if="check.refusal" class="danger text" role="alert">{{ check.refusal }}</p>
        <template v-else>
          <p role="status">The restore was checked and nothing has changed yet.</p>
          <label
            v-if="check.can_restore_owners"
            class="row"
            title="The roles must exist on the server; they are not in the backup"
          >
            <input v-model="dialog.owners" type="checkbox" />Also restore owners and privileges
          </label>
          <div v-if="check.confirm !== null" class="field">
            <label for="restore-confirm">Type `{{ check.confirm }}` to go on:</label>
            <input id="restore-confirm" v-model="dialog.confirmation" autocomplete="off" spellcheck="false" />
          </div>
        </template>
      </div>
      <p v-if="dialog.job !== null" class="row" role="status">
        <span class="spinner" />Restoring; progress and Cancel are in the jobs list.
      </p>

      <div v-if="dialog.confirmDelete" class="row">
        <span class="danger">Delete this backup? Its manifest and data file are removed.</span>
        <button type="button" class="btn" @click="backup.confirmDeletion()">Delete backup</button>
        <button type="button" class="btn" @click="backup.cancelDelete()">Keep it</button>
      </div>
    </form>
    <template #footer>
      <button
        type="button"
        class="btn"
        :disabled="dialog.selected === null || dialog.confirmDelete"
        @click="backup.requestDelete()"
      >
        Delete...
      </button>
      <span class="spacer" />
      <button type="button" class="btn" @click="backup.closeRestore()">Close</button>
      <button v-if="check" type="submit" form="restore-form" class="btn primary" :disabled="!restoreReady(dialog)">
        Restore
      </button>
      <button
        v-else
        type="submit"
        form="restore-form"
        class="btn primary"
        :disabled="dialog.selected === null || dialog.job !== null"
      >
        Review restore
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

fieldset.backups {
  flex-direction: column;
  flex-wrap: nowrap;
  gap: 2px;
  max-height: 170px;
  overflow: auto;
}

.entry {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.review {
  display: flex;
  flex-direction: column;
  gap: 8px;
}

.text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.warn {
  color: var(--warning);
}
</style>
