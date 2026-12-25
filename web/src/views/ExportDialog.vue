<script setup lang="ts">
// What the export store offers and refuses, drawn: the rows or tables, where to and in which
// format, and the progress of what was started here.
import type { ExportFormat } from "@protocol";
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { kindLabel } from "@/lib/format";
import { exportKey } from "@/lib/paths";
import { useExport } from "@/stores/export";
import { useJobs } from "@/stores/jobs";
import { useStorage } from "@/stores/storage";
import JobRow from "./JobRow.vue";

const ex = useExport();
const jobs = useJobs();
const storage = useStorage();

const FORMATS: [ExportFormat, string][] = [
  ["Csv", "CSV"],
  ["Json", "JSON"],
  ["Sql", "SQL"],
  ["Parquet", "Parquet"],
];

const watched = computed(() => ex.watching.flatMap((id) => jobs.job(id) ?? []));
const tables = computed(() => ex.tables.length);
const files = computed(() => ex.files());
const title = computed(() =>
  tables.value === 0 ? "Export results" : tables.value === 1 ? "Export table" : `Export ${tables.value} tables`,
);
const current = computed(() => storage.find(ex.destination));
const path = computed(() => {
  const key = exportKey(ex.folder, ex.name, ex.format);
  return current.value && key ? `${current.value.location.replace(/\/+$/, "")}/${key}` : null;
});
const refused = computed(() => typeof ex.rerun === "object" && "Refused" in ex.rerun);
const why = computed(() =>
  typeof ex.rerun !== "object" ? null : "Refused" in ex.rerun ? ex.rerun.Refused : ex.rerun.NeedsConfirmation,
);
const needsConfirmation = computed(() => typeof ex.rerun === "object" && "NeedsConfirmation" in ex.rerun);
const rows = computed({
  get: () => (ex.selectedOnly ? "ticked" : ex.onScreen ? "screen" : "all"),
  set: (value: string) => {
    ex.selectedOnly = value === "ticked";
    ex.onScreen = value === "screen";
  },
});
const unconfirmed = computed(
  () => !tables.value && needsConfirmation.value && rows.value === "all" && !ex.confirmRerun,
);
const label = computed(() => {
  if (!tables.value) return ex.selectedOnly ? `Export ${ex.tickedCount()} rows` : "Export";
  return title.value;
});

function manage(): void {
  storage.open();
}
</script>

<template>
  <AppDialog :title="title" width="640px" @close="ex.close()">
    <template #subtitle>
      <p class="muted">Writes new files to a storage. Existing files are never overwritten.</p>
    </template>

    <template v-if="watched.length">
      <JobRow v-for="job in watched" :key="job.id" :job="job" />
      <p class="small muted">Closing this window does not stop the export.</p>
    </template>

    <form v-else id="export-form" class="fields" @submit.prevent="ex.start()">
      <div class="field">
        <label for="export-destination">Destination</label>
        <div class="row">
          <select
            id="export-destination"
            class="grow"
            :value="ex.destination ?? ''"
            @change="ex.chooseDestination(($event.target as HTMLSelectElement).value)"
          >
            <option v-if="!storage.destinations.length" value="">No storage connections yet</option>
            <option v-for="d in storage.destinations" :key="d.name" :value="d.name">
              {{ d.name }} ({{ kindLabel(d.kind) }})
            </option>
          </select>
          <button type="button" class="btn" @click="manage">Manage connections...</button>
        </div>
        <p v-if="current" class="small muted">Files go to {{ current.location }}</p>
      </div>
      <div class="pair">
        <div class="field">
          <label for="export-folder">Folder path</label>
          <input id="export-folder" v-model="ex.folder" autocomplete="off" placeholder="Optional, e.g. exports/customers/" />
        </div>
        <div v-if="!tables" class="field">
          <label for="export-name">File name</label>
          <input id="export-name" v-model="ex.name" autofocus autocomplete="off" placeholder="fathom-export" />
        </div>
      </div>
      <div v-if="tables" class="field">
        <span class="label">One file per table</span>
        <ul class="files small" tabindex="0" aria-label="Files that will be written">
          <li v-for="file in files" :key="file">{{ file }}</li>
        </ul>
      </div>
      <p v-else-if="path" class="small muted path">{{ path }}</p>

      <fieldset>
        <legend>Format</legend>
        <label v-for="[value, name] in FORMATS" :key="value" class="row">
          <input v-model="ex.format" type="radio" name="format" :value="value" />{{ name }}
        </label>
      </fieldset>

      <fieldset v-if="!tables">
        <legend>Rows</legend>
        <label v-if="!refused" class="row" title="The query is run again, without the grid's limit">
          <input v-model="rows" type="radio" name="rows" value="all" />All ({{ ex.rowCount() }}+)
        </label>
        <label v-if="ex.rerun !== 'Allowed'" class="row" title="The rows in the grid; nothing is executed">
          <input v-model="rows" type="radio" name="rows" value="screen" />On screen ({{ ex.rowCount() }})
        </label>
        <label class="row">
          <input v-model="rows" type="radio" name="rows" value="ticked" :disabled="!ex.tickedCount()" />Selected rows
          ({{ ex.tickedCount() }})
        </label>
      </fieldset>
      <template v-if="!tables">
        <p v-if="why" class="warn">{{ why }}</p>
        <label v-if="needsConfirmation && rows === 'all'" class="row">
          <input v-model="ex.confirmRerun" type="checkbox" />Execute this statement again
        </label>
        <p v-if="rows === 'screen' && ex.screenTruncated()" class="danger">
          The grid holds only the first {{ ex.rowCount() }} rows; the others are not exported.
        </p>
      </template>
      <p class="small muted note">
        {{
          tables
            ? "Exports every row of each table."
            : rows === "all"
              ? "Runs the query again and exports every row it returns."
              : "Exports the rows on screen; nothing is executed."
        }}
      </p>
    </form>
    <p v-if="ex.error" class="danger error" role="alert">{{ ex.error }}</p>

    <template #footer>
      <template v-if="watched.length">
        <button type="button" class="btn" @click="ex.cancelWatched()">Cancel export</button>
        <button type="button" class="btn primary" @click="ex.close()">Run in background</button>
      </template>
      <template v-else>
        <button type="button" class="btn" @click="ex.close()">Cancel</button>
        <button type="submit" form="export-form" class="btn primary" :disabled="!current || unconfirmed">
          {{ label }}
        </button>
      </template>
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

.pair {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
  gap: 10px;
}

fieldset {
  display: flex;
  flex-wrap: wrap;
  gap: 14px;
  border: 0;
  padding: 0;
  margin: 0;
}

legend {
  font-size: 12px;
  color: var(--text-muted);
  padding: 0;
  margin-bottom: 3px;
}

.files {
  margin: 0;
  padding: 4px 8px 4px 24px;
  max-height: 110px;
  overflow: auto;
  border: 1px solid var(--border);
  border-radius: 6px;
}

.path,
.error {
  overflow-wrap: anywhere;
  white-space: pre-wrap;
}

.note {
  background: var(--surface);
  border-radius: 6px;
  padding: 6px 10px;
}

.warn {
  color: var(--warning);
}
</style>
