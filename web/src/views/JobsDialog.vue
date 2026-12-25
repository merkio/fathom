<script setup lang="ts">
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { useJobs } from "@/stores/jobs";
import JobRow from "./JobRow.vue";

const jobs = useJobs();
const newest = computed(() => [...jobs.list].reverse());
</script>

<template>
  <AppDialog title="Jobs" width="560px" @close="jobs.open = false">
    <template #subtitle>
      <p class="muted">Exports, backups and restores on this server. They go on when this page is closed.</p>
    </template>
    <p v-if="!jobs.list.length" class="muted">Nothing has run yet.</p>
    <JobRow v-for="job in newest" :key="job.id" :job="job" />
    <template #footer>
      <button type="button" class="btn" @click="jobs.clearFinished()">Clear finished</button>
      <button type="button" class="btn primary" autofocus @click="jobs.open = false">Close</button>
    </template>
  </AppDialog>
</template>
