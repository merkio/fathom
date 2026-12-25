<script setup lang="ts">
// A provider and one of its models; the assistant and inline suggestions each have their own.
import { computed } from "vue";
import { useAi } from "@/stores/ai";

const props = defineProps<{ prefix: string; label: string; provider: string | null; model: string | null }>();
const emit = defineEmits<{ provider: [id: string]; model: [id: string] }>();
const ai = useAi();

const state = computed(() => ai.provider(props.provider));
const models = computed(() => (state.value?.models.kind === "ready" ? state.value.models.models : []));
const value = (event: Event) => (event.target as HTMLSelectElement).value;
</script>

<template>
  <div class="row pick">
    <select
      :id="`${prefix}-provider`"
      :aria-label="`${label} provider`"
      :value="provider ?? ''"
      @change="emit('provider', value($event))"
    >
      <option v-if="provider === null" value="">Provider...</option>
      <option v-for="p in ai.providers" :key="p.id" :value="p.id">{{ p.id }}</option>
    </select>
    <select
      class="grow"
      :aria-label="`${label} model`"
      :value="model ?? ''"
      :disabled="provider === null"
      @change="emit('model', value($event))"
    >
      <option v-if="model === null" value="">
        {{ state?.models.kind === "loading" ? "Loading models..." : "Model..." }}
      </option>
      <option v-else-if="!models.some((m) => m.id === model)" :value="model">{{ model }}</option>
      <option v-for="m in models" :key="m.id" :value="m.id">{{ m.display_name }}</option>
    </select>
  </div>
  <p v-if="state?.models.kind === 'failed'" class="small danger text" role="alert">{{ state.models.error }}</p>
</template>

<style scoped>
.pick {
  gap: 6px;
}

select {
  min-width: 0;
}

.grow {
  flex: 1;
}

.text {
  overflow-wrap: anywhere;
}
</style>
