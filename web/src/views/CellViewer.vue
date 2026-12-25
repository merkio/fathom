<script setup lang="ts">
import type { Value } from "@protocol";
import { computed, ref } from "vue";
import AppDialog from "@/components/AppDialog.vue";
import { copyText } from "@/lib/clipboard";
import { byteLength, display, hexDump, kindOf } from "@/lib/values";

const props = defineProps<{ column: string; type: string; value: Value }>();
const emit = defineEmits<{ close: [] }>();

const kind = computed(() => kindOf(props.value));
const bytes = computed(() => (typeof props.value === "object" && "Bytes" in props.value ? props.value.Bytes : null));
const text = computed(() => (bytes.value === null ? display(props.value) : hexDump(bytes.value)));
const size = computed(() => {
  if (kind.value === "null") return "no value";
  if (bytes.value !== null) return `${byteLength(bytes.value)} bytes`;
  return `${Array.from(text.value).length} characters`;
});
const copied = ref(false);

async function copy(): Promise<void> {
  copied.value = await copyText(kind.value === "null" ? "" : text.value);
}
</script>

<template>
  <AppDialog :title="column" width="720px" @close="emit('close')">
    <template #subtitle>
      <p class="muted">{{ type }}, {{ size }}</p>
    </template>
    <p v-if="kind === 'null'" class="null">NULL</p>
    <p v-else-if="text === ''" class="muted">Empty text</p>
    <pre v-else tabindex="0" :aria-label="`Value of ${column}`" :class="{ binary: bytes !== null }">{{ text }}</pre>
    <template #footer>
      <span v-if="copied" class="muted" role="status">Copied</span>
      <span class="spacer" />
      <button type="button" class="btn" @click="copy">Copy</button>
      <button type="button" class="btn primary" autofocus @click="emit('close')">Done</button>
    </template>
  </AppDialog>
</template>

<style scoped>
pre {
  margin: 8px 0;
  max-height: 55vh;
  overflow: auto;
  padding: 10px;
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 6px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

pre.binary {
  white-space: pre;
  overflow-wrap: normal;
}

.null {
  font-style: italic;
  color: var(--text-muted);
  margin: 8px 0;
}
</style>
