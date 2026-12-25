<script setup lang="ts">
import AppDialog from "@/components/AppDialog.vue";
import { useStorage } from "@/stores/storage";

const storage = useStorage();
</script>

<template>
  <AppDialog title="Delete storage connection?" @close="storage.cancelDelete()">
    <p>Delete the storage connection `{{ storage.deleting }}` and its saved keys? The files stored there are not touched.</p>
    <template #footer>
      <button type="button" class="btn" autofocus @click="storage.cancelDelete()">Keep it</button>
      <button type="button" class="btn primary" @click="storage.confirmDelete()">Delete storage connection</button>
    </template>
  </AppDialog>
</template>
