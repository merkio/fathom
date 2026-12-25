<script setup lang="ts">
import AppDialog from "@/components/AppDialog.vue";
import { ACTIONS, formatCombo, reserved, useKeys } from "@/stores/keys";
import { useUi } from "@/stores/ui";

const keys = useKeys();
const ui = useUi();
</script>

<template>
  <AppDialog title="Keyboard shortcuts" width="680px" @close="ui.dialog = null">
    <template #subtitle>
      <p class="muted">
        Change them in the [keys] table of the server's fathom.toml (see fathom.example.toml), then restart the
        server.
      </p>
    </template>
    <div class="scroll" tabindex="0" role="region" aria-label="Shortcuts">
      <table>
        <thead>
          <tr>
            <th scope="col">Action</th>
            <th scope="col">Shortcut</th>
            <th scope="col">Name in fathom.toml</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="[action, label] in ACTIONS" :key="action">
            <td>{{ label }}</td>
            <td :class="{ changed: keys.changed(action) }">
              {{ keys.bindings(action).map((k) => formatCombo(k)).join("  or  ") || "not assigned" }}
              <span v-if="keys.bindings(action).some(reserved)" class="small warn">
                (the browser keeps this combination)
              </span>
            </td>
            <td class="mono muted">{{ action }}</td>
          </tr>
        </tbody>
      </table>
    </div>
    <div v-if="keys.problems.length" class="problems">
      <strong>Problems in [keys]</strong>
      <p v-for="p in keys.problems" :key="p" class="small">{{ p }}</p>
    </div>
    <p class="small muted">
      Highlighted shortcuts come from fathom.toml. Where a browser uses a combination itself, the web app has a
      default of its own. Copy, paste and text editing keys belong to your system.
    </p>
    <template #footer>
      <button type="button" class="btn primary" autofocus @click="ui.dialog = null">Close</button>
    </template>
  </AppDialog>
</template>

<style scoped>
.scroll {
  max-height: 52vh;
  overflow: auto;
}

table {
  width: 100%;
  border-collapse: collapse;
}

th,
td {
  text-align: left;
  padding: 3px 8px 3px 0;
}

th {
  font-size: 12px;
  color: var(--text-muted);
}

.changed {
  color: var(--accent-text);
  font-weight: 600;
}

.warn {
  color: var(--warning);
}

.problems {
  margin: 8px 0;
  padding: 8px 12px;
  border-radius: 6px;
  background: var(--warning-soft);
  color: var(--warning);
  overflow-wrap: anywhere;
}
</style>
