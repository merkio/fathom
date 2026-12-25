<script setup lang="ts">
// One job: its file, how far it is, and Cancel while it runs.
import { computed } from "vue";
import { sizeLabel } from "@/lib/format";
import { isActive, useJobs, type Job } from "@/stores/jobs";

const props = defineProps<{ job: Job }>();
const jobs = useJobs();

const title = computed(() =>
  props.job.kind === "Export"
    ? props.job.file
    : props.job.kind === "Backup"
      ? `Backup of ${props.job.file}`
      : `Restore into ${props.job.file}`,
);

const progress = computed(() => {
  const j = props.job;
  if (j.kind === "Export") return `${j.rows} rows, ${sizeLabel(j.bytes)}`;
  if (j.kind === "Backup") return `${sizeLabel(j.bytes)} written`;
  const doing = j.phase === "Restoring" ? "Restoring" : "Checking the file";
  const total = j.total === null ? "" : ` of ${sizeLabel(j.total)}`;
  return `${doing}: ${sizeLabel(j.bytes)}${total}`;
});

const status = computed((): [string, string] => {
  const state = props.job.state;
  switch (state.kind) {
    case "queued":
      return ["Waiting for a free slot", "muted"];
    case "running":
      return [progress.value, "muted"];
    case "cancelling":
      return ["Cancelling...", "muted"];
    case "cancelled":
      return [props.job.kind === "Restore" ? "Cancelled" : "Cancelled; no file was written", "muted"];
    case "failed":
      return [state.error, "danger"];
    case "done": {
      const { done } = state;
      if (props.job.kind === "Backup") return [`Backed up: ${sizeLabel(done.bytes)} - ${done.location}`, "ok"];
      if (props.job.kind === "Restore") return [`Restored into ${done.location}`, "ok"];
      const more = done.truncated ? " (row limit reached)" : "";
      return [`Done: ${progress.value}${more} - ${done.location}`, "ok"];
    }
  }
  return ["", ""];
});
const running = computed(() => props.job.state.kind === "running" || props.job.state.kind === "cancelling");
</script>

<template>
  <div class="job">
    <div class="row">
      <span v-if="running" class="spinner" aria-hidden="true" />
      <strong class="title">{{ title }}</strong>
      <span class="muted">{{ job.destination }}</span>
      <span class="spacer" />
      <button
        v-if="isActive(job.state)"
        type="button"
        class="btn"
        :disabled="job.state.kind === 'cancelling'"
        :aria-label="`Cancel ${title}`"
        @click="jobs.cancel(job.id)"
      >
        Cancel
      </button>
    </div>
    <p class="small text" :class="status[1]">{{ status[0] }}</p>
    <p v-if="job.note" class="small text warn">{{ job.note }}</p>
    <p v-if="job.holdsSession && isActive(job.state)" class="small warn">
      Runs in the tab's session: other queries of that session wait until it is done.
    </p>
  </div>
</template>

<style scoped>
.job {
  border-bottom: 1px solid var(--border);
  padding: 6px 0;
}

.title,
.text {
  overflow-wrap: anywhere;
}

.text {
  white-space: pre-wrap;
}

.ok {
  color: var(--success);
}

.warn {
  color: var(--warning);
}
</style>
