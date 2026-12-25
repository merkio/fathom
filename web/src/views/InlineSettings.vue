<script setup lang="ts">
// Inline suggestions. Off by default; turning them on sends typing context to the chosen
// provider, so the warning is right where the switch is.
import { useInline } from "@/stores/inline";
import ModelPicker from "./ModelPicker.vue";

const props = defineProps<{ prefix: string }>();
const inline = useInline();
</script>

<template>
  <div class="inline">
    <label class="row">
      <input
        type="checkbox"
        :checked="inline.settings.enabled"
        @change="inline.setEnabled(($event.target as HTMLInputElement).checked)"
      />
      Suggest completions as I type (off by default)
    </label>
    <p class="small warn">
      While this is on, after each pause in typing the text around your cursor and your schema (names and types,
      never row data) are sent to {{ inline.settings.provider ?? "the selected provider" }}. With a local Ollama
      model they stay on the server's side. A small, fast model works best.
    </p>
    <p class="small muted">Tab accepts a suggestion. Each connection can override this in its settings.</p>
    <ModelPicker
      :prefix="props.prefix"
      label="Inline suggestions"
      :provider="inline.settings.provider"
      :model="inline.settings.model"
      @provider="inline.selectProvider"
      @model="inline.selectModel"
    />
    <p
      v-if="inline.settings.enabled && (!inline.settings.provider || !inline.settings.model)"
      class="small warn"
    >
      Choose a provider and model for it to work.
    </p>
    <p v-if="inline.error" class="small danger" role="alert">Last inline request failed: {{ inline.error }}</p>
  </div>
</template>

<style scoped>
.inline {
  display: flex;
  flex-direction: column;
  gap: 6px;
}

.warn {
  color: var(--warning);
}
</style>
