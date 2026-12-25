<script setup lang="ts">
// The assistant's provider, model and API key. A saved key is never shown again.
import { computed } from "vue";
import { useAi } from "@/stores/ai";
import { useServer } from "@/stores/server";
import ModelPicker from "./ModelPicker.vue";

const props = defineProps<{ prefix: string }>();
const ai = useAi();
const server = useServer();
const provider = computed(() => ai.selectedProvider);
</script>

<template>
  <p v-if="!ai.providers.length" class="muted">No AI providers are configured.</p>
  <template v-else>
    <ModelPicker
      :prefix="props.prefix"
      label="Assistant"
      :provider="ai.settings.provider"
      :model="ai.settings.model"
      @provider="ai.selectProvider"
      @model="ai.selectModel"
    />
    <button type="button" class="link small" :disabled="!ai.settings.provider" @click="ai.refreshModels()">
      Reload the model list
    </button>
    <form v-if="provider?.needsKey" class="row key" @submit.prevent="ai.saveKey()">
      <input
        v-model="ai.apiKeyInput"
        type="password"
        aria-label="API key"
        autocomplete="new-password"
        :placeholder="provider.keySet ? 'API key saved (enter a new one to replace)' : 'API key'"
      />
      <button type="submit" class="btn">Save key</button>
      <button v-if="provider.keySet" type="button" class="btn" @click="ai.clearKey()">Remove</button>
    </form>
    <p v-if="provider?.needsKey && server.secretsNote" class="small muted">{{ server.secretsNote }}</p>
  </template>
</template>

<style scoped>
.link {
  align-self: flex-start;
}

.key {
  flex-wrap: wrap;
  gap: 6px;
}

input {
  flex: 1;
  min-width: 120px;
}
</style>
