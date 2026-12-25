<script setup lang="ts">
// Exactly what a request would send.
import { computed } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { useAi } from "@/stores/ai";

const ai = useAi();
const preview = computed(() => ai.preview!);
</script>

<template>
  <AppDialog title="What will be sent" width="720px" @close="ai.closePreview()">
    <template #subtitle>
      <p class="muted">To {{ preview.provider }} ({{ preview.model }}), template {{ preview.template }}</p>
    </template>
    <p>
      Schema: {{ preview.schema_tables_sent }} of {{ preview.schema_tables_total }} tables. Row data:
      {{ preview.includes_sample_rows ? "INCLUDED (you ticked the box)" : "not included" }}.
    </p>
    <div class="sent" tabindex="0" role="region" aria-label="The prompt">
      <h2>System</h2>
      <pre>{{ preview.system }}</pre>
      <template v-for="(m, i) in preview.messages" :key="i">
        <h2>{{ m.role }}</h2>
        <pre>{{ m.content }}</pre>
      </template>
    </div>
    <template #footer>
      <button type="button" class="btn primary" autofocus @click="ai.closePreview()">Close</button>
    </template>
  </AppDialog>
</template>

<style scoped>
.sent {
  max-height: 55vh;
  overflow: auto;
}

h2 {
  font-size: 12px;
  margin: 8px 0 2px;
}

pre {
  margin: 0;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}
</style>
