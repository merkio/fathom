<script setup lang="ts">
import { computed, ref } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { useConnections } from "@/stores/connections";
import { TLS_MODES, tlsModeOf, withTlsMode } from "@/stores/form";
import { useServer } from "@/stores/server";

const connections = useConnections();
const server = useServer();
const form = computed(() => connections.form!);
const editing = computed(() => form.value.base !== null);
const tab = ref<"connection" | "advanced">("connection");

/** The offered kinds, and the profile's own if the server no longer offers it. */
const kinds = computed(() =>
  server.driverKinds.includes(form.value.driverKind)
    ? server.driverKinds
    : [...server.driverKinds, form.value.driverKind],
);
const tls = computed(() => TLS_MODES[form.value.driverKind]);
const tlsMode = computed({
  get: () => tlsModeOf(form.value.extraOptions),
  set: (mode: string) => (form.value.extraOptions = withTlsMode(form.value.extraOptions, mode)),
});

function choose(value: "connection" | "advanced", event?: KeyboardEvent): void {
  tab.value = value;
  if (event) document.getElementById(`form-tab-${value}`)?.focus();
}

function arrows(event: KeyboardEvent): void {
  if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
  event.preventDefault();
  choose(tab.value === "connection" ? "advanced" : "connection");
  void Promise.resolve().then(() => document.getElementById(`form-tab-${tab.value}`)?.focus());
}

function submit(): void {
  if (editing.value) connections.saveForm();
  else connections.saveFormAndChoose();
}
</script>

<template>
  <AppDialog
    :title="editing ? 'Edit database instance' : 'Add database instance'"
    width="620px"
    @close="connections.cancelForm()"
  >
    <template #subtitle>
      <p class="muted">Save a connection, then select the databases you want to see.</p>
    </template>
    <div class="tabs" role="tablist" aria-label="Connection settings">
      <button
        v-for="[value, label] in [
          ['connection', 'Connection'],
          ['advanced', 'TLS / SSL and options'],
        ] as const"
        :id="`form-tab-${value}`"
        :key="value"
        type="button"
        role="tab"
        :aria-selected="tab === value"
        aria-controls="form-panel"
        :tabindex="tab === value ? 0 : -1"
        @click="choose(value)"
        @keydown="arrows"
      >
        {{ label }}
      </button>
    </div>
    <form id="connection-form" @submit.prevent="submit">
      <div id="form-panel" role="tabpanel" :aria-labelledby="`form-tab-${tab}`" class="panel">
        <template v-if="tab === 'connection'">
          <div class="field">
            <label for="f-engine">Database engine</label>
            <select id="f-engine" v-model="form.driverKind">
              <option v-for="kind in kinds" :key="kind" :value="kind">{{ kind }}</option>
            </select>
          </div>
          <div class="field">
            <label for="f-name">Instance name</label>
            <input id="f-name" v-model="form.name" autofocus autocomplete="off" />
          </div>
          <div class="pair wide">
            <div class="field">
              <label for="f-host">Host</label>
              <input id="f-host" v-model="form.host" autocomplete="off" />
            </div>
            <div class="field">
              <label for="f-port">Port</label>
              <input id="f-port" v-model="form.port" inputmode="numeric" placeholder="driver default" />
            </div>
          </div>
          <div class="pair">
            <div class="field">
              <label for="f-database">Database (optional)</label>
              <input id="f-database" v-model="form.database" autocomplete="off" />
            </div>
            <div class="field">
              <label for="f-user">Username</label>
              <input id="f-user" v-model="form.username" autocomplete="off" />
            </div>
          </div>
          <div class="field">
            <label for="f-password">Password</label>
            <input
              id="f-password"
              v-model="form.password"
              type="password"
              autocomplete="new-password"
              :placeholder="editing ? 'unchanged' : ''"
              aria-describedby="f-password-note"
            />
            <p id="f-password-note" class="small muted">
              {{ server.secretsNote ?? "Saved in the server's keychain, never in the settings file." }}
            </p>
          </div>
          <label class="row">
            <input v-model="form.readOnly" type="checkbox" />
            Read-only: only allow plain reads (blocks writes and DDL)
          </label>
          <div class="field">
            <label for="f-inline">AI inline suggestions</label>
            <select id="f-inline" v-model="form.inlineAi">
              <option :value="null">Use the global setting</option>
              <option :value="true">On for this connection</option>
              <option :value="false">Off for this connection</option>
            </select>
          </div>
        </template>
        <template v-else>
          <div v-if="tls" class="field">
            <label for="f-tls">TLS mode</label>
            <select id="f-tls" v-model="tlsMode">
              <option value="">Driver default</option>
              <option v-for="mode in tls" :key="mode" :value="mode">{{ mode }}</option>
              <option v-if="tlsMode && !tls.includes(tlsMode)" :value="tlsMode">{{ tlsMode }}</option>
            </select>
          </div>
          <div class="field">
            <label for="f-options">Driver options (one key=value per line)</label>
            <textarea id="f-options" v-model="form.extraOptions" rows="6" class="mono" />
            <p class="small muted">
              TLS: sslmode (disable, prefer, require, verify-ca, verify-full). ClickHouse: secure=true.
              <template v-if="server.welcome?.host.hosted">
                This server does not take certificate files or socket paths from the browser; declare such a
                connection in its fathom.toml.
              </template>
            </p>
          </div>
        </template>
      </div>
    </form>
    <p v-if="server.status?.kind === 'error'" class="status danger" role="alert">{{ server.status.text }}</p>
    <p v-else-if="server.status && !connections.testing" class="status muted" role="status">
      {{ server.status.text }}
    </p>
    <template #footer>
      <button type="button" class="btn" :disabled="connections.testing" @click="connections.testForm()">
        Test connection
      </button>
      <span v-if="connections.testing" class="row muted" role="status"><span class="spinner" />Testing...</span>
      <span class="spacer" />
      <button type="button" class="btn" @click="connections.cancelForm()">Cancel</button>
      <template v-if="editing">
        <button type="submit" form="connection-form" class="btn primary">Save</button>
      </template>
      <template v-else>
        <button type="button" class="btn" @click="connections.saveForm()">Save only</button>
        <button type="submit" form="connection-form" class="btn primary">Connect &amp; choose databases</button>
      </template>
    </template>
  </AppDialog>
</template>

<style scoped>
.tabs {
  display: flex;
  gap: 4px;
  border-bottom: 1px solid var(--border);
  margin-bottom: 10px;
}

.tabs button {
  border: 0;
  border-bottom: 2px solid transparent;
  background: none;
  padding: 5px 8px;
  color: var(--text-muted);
  cursor: pointer;
}

.tabs button[aria-selected="true"] {
  color: var(--text);
  border-bottom-color: var(--accent);
}

.panel {
  display: flex;
  flex-direction: column;
  gap: 10px;
  min-height: 390px;
}

.pair {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: 10px;
}

.pair.wide {
  grid-template-columns: 3fr 1fr;
}

.status {
  margin-top: 8px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
