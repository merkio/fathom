<script setup lang="ts">
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { useSaved } from "@/stores/saved";
import { useServer } from "@/stores/server";

const saved = useSaved();
const server = useServer();
const dialog = computed(() => saved.dialog!);
</script>

<template>
  <AppDialog :title="dialog.asNew ? 'Save query as' : 'Save query'" @close="saved.cancelDialog()">
    <template #subtitle>
      <p class="muted">Keep this SQL under a name, to open it again from the sidebar.</p>
    </template>
    <form id="save-form" class="field" @submit.prevent="saved.confirmSave()">
      <label for="save-name">Name</label>
      <input id="save-name" v-model="dialog.name" autofocus placeholder="customers.sql" autocomplete="off" />
    </form>
    <p v-if="server.status?.kind === 'error'" class="danger" role="alert">{{ server.status.text }}</p>
    <template #footer>
      <button type="button" class="btn" @click="saved.cancelDialog()">Cancel</button>
      <button type="submit" form="save-form" class="btn primary">Save</button>
    </template>
  </AppDialog>
</template>
