<script setup lang="ts">
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { useConnections } from "@/stores/connections";

const connections = useConnections();
const name = computed(() => connections.find(connections.deleting ?? "")?.name ?? "");
</script>

<template>
  <AppDialog title="Delete connection?" @close="connections.cancelDelete()">
    <p>Delete `{{ name }}` and its saved password? The databases on the server are not touched.</p>
    <template #footer>
      <button type="button" class="btn" autofocus @click="connections.cancelDelete()">Keep it</button>
      <button type="button" class="btn primary" @click="connections.confirmDelete()">Delete connection</button>
    </template>
  </AppDialog>
</template>
