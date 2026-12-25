<script setup lang="ts">
import AppDialog from "@/components/AppDialog.vue";
import { useWorkspace } from "@/stores/workspace";

const workspace = useWorkspace();
</script>

<template>
  <AppDialog title="Switch database?" @close="workspace.cancelDatabaseSwitch()">
    <p>
      This tab has row edits that are not applied. Switching to `{{ workspace.confirmSwitch?.database }}` drops
      them.
    </p>
    <template #footer>
      <button type="button" class="btn" autofocus @click="workspace.cancelDatabaseSwitch()">Cancel</button>
      <button type="button" class="btn primary" @click="workspace.confirmDatabaseSwitch()">
        Discard and switch
      </button>
    </template>
  </AppDialog>
</template>
