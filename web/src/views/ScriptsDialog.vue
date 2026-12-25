<script setup lang="ts">
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import Icon from "@/components/Icon.vue";
import { kindLabel, sizeLabel } from "@/lib/format";
import { useScripts } from "@/stores/scripts";
import { useStorage } from "@/stores/storage";

const scripts = useScripts();
const storage = useStorage();

const dialog = computed(() => scripts.dialog!);
const saving = computed(() => dialog.value.mode === "save");
const files = computed(() => scripts.files());
const note = computed((): [string, string] | null => {
  const listing = dialog.value.files;
  if (listing.kind === "loading") return null;
  if (listing.kind === "failed") return [listing.error, "danger"];
  if (listing.value.truncated) return ["There are more files than are shown.", "warn"];
  return listing.value.files.length ? null : ["No .sql files here.", "muted"];
});
</script>

<template>
  <AppDialog :title="saving ? 'Save to storage' : 'Open from storage'" width="600px" :back="scripts.back" @close="scripts.close()">
    <template #subtitle>
      <p class="muted">
        {{
          saving
            ? "Writes the SQL as a new .sql file. Existing files are never overwritten."
            : "Opens a .sql file in a new tab. It is not run."
        }}
      </p>
    </template>
    <div class="fields">
      <div class="field">
        <label for="script-storage">Storage</label>
        <div class="row">
          <select
            id="script-storage"
            class="grow"
            :value="dialog.destination ?? ''"
            @change="scripts.choose(($event.target as HTMLSelectElement).value)"
          >
            <option v-if="!storage.destinations.length" value="">No storage configured</option>
            <option v-for="d in storage.destinations" :key="d.name" :value="d.name">
              {{ d.name }} ({{ kindLabel(d.kind) }})
            </option>
          </select>
          <button type="button" class="btn" @click="storage.open()">Manage connections...</button>
        </div>
      </div>

      <form v-if="saving" id="script-form" class="fields" @submit.prevent="scripts.save()">
        <div class="field">
          <label for="script-folder">Folder path</label>
          <input id="script-folder" v-model="dialog.folder" autocomplete="off" placeholder="queries/reports/" />
        </div>
        <div class="field">
          <label for="script-name">File name</label>
          <input id="script-name" v-model="dialog.name" autofocus autocomplete="off" placeholder="script.sql" />
        </div>
      </form>

      <template v-else>
        <div class="row">
          <input
            v-model="dialog.filter"
            class="grow"
            type="search"
            aria-label="Filter by name"
            placeholder="Filter by name..."
            autofocus
          />
          <button type="button" class="btn" @click="scripts.refresh()">Refresh</button>
        </div>
        <p v-if="dialog.files.kind === 'loading'" class="row muted" role="status">
          <span class="spinner" />Listing...
        </p>
        <ul tabindex="0" aria-label="SQL files">
          <li v-for="f in files" :key="f.path">
            <template v-if="dialog.confirmDelete === f.path">
              <span class="danger path">Delete `{{ f.path }}` from the storage?</span>
              <button type="button" class="btn" @click="scripts.confirmDeletion()">Delete</button>
              <button type="button" class="btn" @click="scripts.cancelDelete()">Keep</button>
            </template>
            <template v-else>
              <button type="button" class="link path" :disabled="dialog.busy" @click="scripts.open(f.path)">
                {{ f.path }}
              </button>
              <span class="small muted">{{ sizeLabel(Number(f.size)) }}</span>
              <button
                type="button"
                class="btn quiet icon"
                :aria-label="`Delete ${f.path}`"
                title="Delete this file"
                @click="scripts.requestDelete(f.path)"
              >
                <Icon name="trash" />
              </button>
            </template>
          </li>
        </ul>
        <p v-if="note" :class="note[1]">{{ note[0] }}</p>
      </template>
      <p v-if="dialog.error" class="danger error" role="alert">{{ dialog.error }}</p>
    </div>
    <template #footer>
      <span v-if="dialog.busy" class="spinner" role="status" aria-label="Working" />
      <button type="button" class="btn" @click="scripts.close()">Close</button>
      <button
        v-if="saving"
        type="submit"
        form="script-form"
        class="btn primary"
        :disabled="dialog.busy || dialog.destination === null"
      >
        Save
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

ul {
  list-style: none;
  margin: 0;
  padding: 0;
  height: 260px;
  overflow: auto;
}

li {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 2px 4px;
}

.path {
  flex: 1;
  min-width: 0;
  text-align: left;
  overflow-wrap: anywhere;
}

.error {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.warn {
  color: var(--warning);
}
</style>
