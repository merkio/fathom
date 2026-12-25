<script setup lang="ts">
// Storage connections: those of fathom.toml (read-only) and the ones added here, with what is
// wrong in the configuration. The form's fields are the server's.
import { computed, ref } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { kindLabel } from "@/lib/format";
import { useServer } from "@/stores/server";
import { useStorage } from "@/stores/storage";

const storage = useStorage();
const server = useServer();

const form = computed(() => storage.form);
const fields = computed(() => (form.value ? storage.fields(form.value.kind) : []));
const current = computed(() => storage.find(storage.dialog?.selected ?? null));
const test = computed(() => (current.value ? storage.tests.get(current.value.name) : undefined));
const testLabel = computed(() =>
  !test.value ? "Not tested" : { testing: "Testing...", ok: "Connected", failed: "Failed" }[test.value.kind],
);
const adding = ref(false);

function add(kind: string): void {
  adding.value = false;
  storage.newForm(kind);
}
</script>

<template>
  <AppDialog title="Storage connections" width="860px" :back="storage.back" @close="storage.close()">
    <template #subtitle>
      <p class="muted">
        Destinations for exports, SQL scripts and backups. Separate from your database connections.
      </p>
    </template>
    <div class="columns">
      <div class="list">
        <ul>
          <li v-for="d in storage.destinations" :key="d.name">
            <button
              type="button"
              class="item"
              :aria-pressed="!form && storage.dialog?.selected === d.name"
              @click="storage.select(d.name)"
            >
              <span class="name">{{ d.name }}</span>
              <span class="small muted">{{ kindLabel(d.kind) }}{{ d.editable ? "" : " · fathom.toml" }}</span>
            </button>
          </li>
        </ul>
        <button
          v-for="kind in storage.addable()"
          :key="kind.kind"
          type="button"
          class="btn"
          @click="add(kind.kind)"
        >
          + Add {{ kind.label }}
        </button>
        <p v-if="!storage.addable().length" class="small muted">No adapters are enabled.</p>
      </div>

      <div class="detail">
        <form v-if="form" id="storage-form" class="fields" @submit.prevent="storage.submit()">
          <h2>{{ form.original ? "Edit connection" : "New connection" }}</h2>
          <div class="field">
            <label for="storage-name">Connection name</label>
            <input id="storage-name" v-model="form.name" autofocus autocomplete="off" />
          </div>
          <div v-for="f in fields" :key="f.key" class="field">
            <label :for="`storage-${f.key}`">{{ f.label }}{{ f.required ? " *" : "" }}</label>
            <select
              v-if="f.choices.length"
              :id="`storage-${f.key}`"
              :value="form.settings[f.key] ?? ''"
              @change="form.settings[f.key] = ($event.target as HTMLSelectElement).value"
            >
              <option v-for="c in f.choices" :key="c" :value="c">{{ c || "None" }}</option>
            </select>
            <input
              v-else-if="f.secret"
              :id="`storage-${f.key}`"
              v-model="form.secrets[f.key]"
              type="password"
              autocomplete="new-password"
              :placeholder="form.storedSecrets ? 'unchanged (type to replace)' : f.hint"
            />
            <input
              v-else
              :id="`storage-${f.key}`"
              v-model="form.settings[f.key]"
              autocomplete="off"
              :placeholder="f.hint"
            />
          </div>
          <p v-if="server.secretsNote" class="small muted">{{ server.secretsNote }}</p>
          <p v-if="form.error" class="danger text" role="alert">{{ form.error }}</p>
          <p v-if="form.test?.kind === 'ok'" class="ok" role="status">
            Connected: a probe file was written and removed.
          </p>
          <p v-else-if="form.test?.kind === 'failed'" class="danger text" role="alert">{{ form.test.error }}</p>
          <p v-else-if="form.test" class="muted" role="status">Testing...</p>
          <div class="row">
            <button type="button" class="btn" :disabled="form.test?.kind === 'testing'" @click="storage.testForm()">
              Test connection
            </button>
            <span class="spacer" />
            <button type="button" class="btn" @click="storage.cancelForm()">Cancel</button>
            <button type="submit" class="btn primary" :disabled="form.busy">Save</button>
          </div>
        </form>

        <template v-else-if="current">
          <div class="row">
            <h2>{{ current.name }}</h2>
            <span class="spacer" />
            <span
              role="status"
              :class="test?.kind === 'ok' ? 'ok' : test?.kind === 'failed' ? 'danger' : 'muted'"
              >{{ testLabel }}</span
            >
          </div>
          <dl>
            <dt>Type</dt>
            <dd>{{ kindLabel(current.kind) }}</dd>
            <dt>Location</dt>
            <dd>{{ current.location }}</dd>
            <dt>Source</dt>
            <dd>{{ current.editable ? "Saved in this app" : "fathom.toml (read-only)" }}</dd>
          </dl>
          <p v-if="test?.kind === 'failed'" class="danger text" role="alert">{{ test.error }}</p>
          <div class="row">
            <button
              type="button"
              class="btn"
              title="Writes and removes a tiny probe file"
              :disabled="test?.kind === 'testing'"
              @click="storage.test(current.name)"
            >
              Test connection
            </button>
            <template v-if="current.editable">
              <button type="button" class="btn" @click="storage.edit(current.name)">Edit</button>
              <button type="button" class="btn danger" @click="storage.requestDelete(current.name)">Delete</button>
            </template>
          </div>
        </template>
        <p v-else class="muted">No storage connections yet. Add one.</p>
      </div>
    </div>
    <div v-if="storage.problems.length" class="problems">
      <strong>Problems in the configuration</strong>
      <p v-for="p in storage.problems" :key="p" class="small">{{ p }}</p>
    </div>
    <template #footer>
      <span class="small muted">Stored keys are never shown. Connections from fathom.toml are read-only.</span>
      <span class="spacer" />
      <button type="button" class="btn" @click="storage.close()">Close</button>
    </template>
  </AppDialog>
</template>

<style scoped>
.columns {
  display: grid;
  grid-template-columns: 250px 1fr;
  gap: 16px;
  min-height: 300px;
}

.list {
  display: flex;
  flex-direction: column;
  gap: 6px;
  border-right: 1px solid var(--border);
  padding-right: 12px;
}

ul {
  list-style: none;
  margin: 0;
  padding: 0;
}

.item {
  display: flex;
  flex-direction: column;
  width: 100%;
  text-align: left;
  border: 0;
  border-radius: 6px;
  background: none;
  padding: 6px 10px;
  cursor: pointer;
}

.item[aria-pressed="true"] {
  background: var(--accent-soft);
}

.item[aria-pressed="true"] .muted {
  color: var(--text);
}

.name,
dd,
h2,
.text {
  overflow-wrap: anywhere;
}

.text {
  white-space: pre-wrap;
}

.detail,
.fields {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-width: 0;
}

dl {
  display: grid;
  grid-template-columns: 90px 1fr;
  gap: 4px 8px;
  margin: 0;
}

dt {
  color: var(--text-muted);
}

dd {
  margin: 0;
}

.ok {
  color: var(--success);
}

.problems {
  margin-top: 10px;
  padding: 8px 12px;
  border-radius: 6px;
  background: var(--warning-soft);
  color: var(--warning);
  overflow-wrap: anywhere;
}
</style>
