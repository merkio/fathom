<script setup lang="ts">
// The bar under the editor: the same assistant in one line. The reply is a draft that reaches
// the editor only on "Insert draft", and nothing is run.
import { computed, ref, watch } from "vue";
import Icon from "@/components/Icon.vue";
import { useAi } from "@/stores/ai";
import { useKeys } from "@/stores/keys";
import { useUi } from "@/stores/ui";

const ai = useAi();
const keys = useKeys();
const ui = useUi();

const prompt = ref<HTMLInputElement | null>(null);
const ready = computed(() => !("error" in ai.ready()));
const run = computed(() => ai.run);
const reply = computed(() => (run.value?.state.kind === "done" ? run.value.state.reply : null));
const summary = computed(() => {
  const r = reply.value;
  if (!r) return "";
  const first = r.explanation.split("\n").find((l) => l.trim()) ?? "";
  if (r.warning) return `Draft ready · ${r.warning}`;
  if (r.sql !== null) return first ? `Draft ready · ${first}` : "Draft ready.";
  return first || r.text;
});

/** The "ask the AI" shortcut. */
watch(
  () => ui.askRequested,
  () => {
    if (prompt.value) prompt.value.focus();
    else ai.showPanel();
  },
);

function ask(): void {
  if (ai.input.trim()) ai.ask("Generate");
}

function insert(): void {
  ai.insertSql(false);
  ai.dismiss();
}
</script>

<template>
  <section class="bar" aria-label="Ask the AI" @keydown.esc="ai.dismiss()">
    <span class="spark" aria-hidden="true">&#x2726;</span>
    <form v-if="!run" class="row grow" @submit.prevent="ask">
      <input
        ref="prompt"
        v-model="ai.input"
        class="grow"
        aria-label="Ask in plain language"
        :disabled="!ready"
        :placeholder="ready ? 'Ask in plain language, stay in your query.' : 'Choose an AI provider and model to ask questions.'"
      />
      <span v-if="ready" class="small muted note">
        Schema only · no row data <kbd aria-hidden="true">{{ keys.hint("ask_ai") }}</kbd>
      </span>
      <button v-else type="button" class="btn" @click="ai.showPanel()">Set up AI</button>
    </form>
    <template v-else>
      <div class="grow state">
        <strong>{{ run.prompt }}</strong>
        <span v-if="run.state.kind === 'streaming'" class="row muted" role="status">
          <span class="spinner" />Drafting...
        </span>
        <span v-else-if="run.state.kind === 'failed'" class="danger" role="alert">{{ run.state.error }}</span>
        <span v-else class="muted" role="status">{{ summary }} Your query stays unchanged until you insert.</span>
      </div>
      <button v-if="run.state.kind === 'streaming'" type="button" class="btn" @click="ai.stop()">Stop</button>
      <template v-else>
        <button v-if="reply && reply.sql !== null" type="button" class="btn primary" @click="insert">
          Insert draft
        </button>
        <button type="button" class="btn quiet" aria-label="Dismiss the draft" @click="ai.dismiss()">
          <Icon name="close" :size="11" />
        </button>
      </template>
    </template>
  </section>
</template>

<style scoped>
.bar {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 5px 10px;
  border-top: 1px solid var(--border);
  background: var(--surface);
  min-height: 40px;
}

.spark {
  color: var(--accent);
}

.grow {
  flex: 1;
  min-width: 0;
}

.state {
  display: flex;
  flex-wrap: wrap;
  gap: 2px 10px;
  max-height: 3.2em;
  overflow: hidden;
}

.note {
  white-space: nowrap;
}
</style>
