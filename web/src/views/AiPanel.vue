<script setup lang="ts">
// The assistant: ask, see what is sent, read the streamed reply, put SQL into the editor.
// SQL is never run from here.
import { computed } from "vue";
import { AI_MODES, overallKind, takesInput, useAi, type AiMode } from "@/stores/ai";
import { useServer } from "@/stores/server";
import { copyText } from "@/lib/clipboard";
import AiProvider from "./AiProvider.vue";
import InlineSettings from "./InlineSettings.vue";
import SafetyBadge from "./SafetyBadge.vue";

const ai = useAi();
const server = useServer();

const ABOUT: Record<AiMode, string> = {
  Generate: "Describe the query you want. SQL already in the editor is sent as context.",
  Explain: "Explains the SQL in the editor.",
  Optimize: "Suggests a faster or clearer version of the SQL in the editor.",
  Fix: "Fixes the last query of this tab if it failed.",
  Chat: "Ask anything about this database.",
};
const run = computed(() => ai.run);
const reply = computed(() => (run.value?.state.kind === "done" ? run.value.state.reply : null));
const badge = computed(() => overallKind(reply.value?.safety?.statements ?? []));

async function copy(sql: string): Promise<void> {
  if (await copyText(sql)) server.info("Copied the SQL");
  else server.error("The browser did not allow copying.");
}
</script>

<template>
  <div class="ai">
    <AiProvider prefix="ai" />

    <div class="modes" role="group" aria-label="What to do">
      <button
        v-for="m in AI_MODES"
        :key="m"
        type="button"
        class="btn quiet"
        :aria-pressed="ai.mode === m"
        @click="ai.mode = m"
      >
        {{ m }}
      </button>
    </div>
    <p class="small muted">{{ ABOUT[ai.mode] }}</p>
    <textarea
      v-if="takesInput(ai.mode)"
      v-model="ai.input"
      rows="3"
      :aria-label="ai.mode === 'Chat' ? 'Message' : 'What you want'"
      :placeholder="ai.mode === 'Chat' ? 'Message' : 'e.g. revenue per customer in 2024'"
    />
    <label class="row" title="Off by default. Rows are real data and are sent to the provider. This request only.">
      <input v-model="ai.includeRows" type="checkbox" />Also share up to 5 result rows with this request
    </label>
    <p v-if="ai.includeRows" class="small warn">Rows from the current result will be sent to the provider.</p>
    <div class="row">
      <button type="button" class="btn primary" :disabled="ai.streaming" @click="ai.ask(ai.mode)">Ask</button>
      <button type="button" class="btn" @click="ai.showPreview(ai.mode)">Show what is sent</button>
      <template v-if="ai.streaming">
        <button type="button" class="btn" @click="ai.stop()">Stop</button>
        <span class="spinner" role="status" aria-label="Waiting for the model" />
      </template>
    </div>
    <p class="small muted">Sent: the dialect, your schema (names and types only) and your text.</p>

    <section aria-label="Reply" class="reply">
      <template v-if="ai.mode === 'Chat' && ai.chat.length">
        <div class="row">
          <strong>Conversation</strong>
          <button type="button" class="link" @click="ai.clearChat()">Clear</button>
        </div>
        <div v-for="(m, i) in ai.chat" :key="i">
          <p class="small muted">{{ m.role === "User" ? "You" : "Assistant" }}</p>
          <p class="text">{{ m.content }}</p>
        </div>
      </template>
      <p v-if="!run" class="muted">Replies appear here.</p>
      <template v-else>
        <p class="muted text">{{ run.prompt }}</p>
        <template v-if="run.state.kind === 'streaming'">
          <p v-if="run.text" class="text" aria-live="polite">{{ run.text }}</p>
          <p v-else class="row muted" role="status"><span class="spinner" />Waiting for the model...</p>
        </template>
        <template v-else-if="run.state.kind === 'failed'">
          <p v-if="run.text" class="text">{{ run.text }}</p>
          <p class="danger text" role="alert">{{ run.state.error }}</p>
        </template>
        <template v-else-if="reply">
          <p v-if="reply.warning" class="warn">{{ reply.warning }}</p>
          <template v-if="reply.sql !== null">
            <div class="row">
              <SafetyBadge v-if="badge" :kind="badge" />
              <span class="small muted">Review it before running</span>
            </div>
            <p v-if="reply.safety?.parse_error" class="small warn text">
              Could not parse this SQL: {{ reply.safety.parse_error }}
            </p>
            <pre tabindex="0" aria-label="SQL of the reply">{{ reply.sql }}</pre>
            <div class="row wrap">
              <button type="button" class="btn" @click="ai.insertSql(false)">Insert into editor</button>
              <button type="button" class="btn" @click="ai.insertSql(true)">Replace editor</button>
              <button type="button" class="btn" @click="copy(reply.sql)">Copy</button>
            </div>
            <p v-if="reply.explanation" class="text">{{ reply.explanation }}</p>
          </template>
          <p v-else class="text">{{ reply.text }}</p>
          <p v-if="reply.usage" class="small muted">
            {{ reply.usage.input_tokens }} input / {{ reply.usage.output_tokens }} output tokens
          </p>
        </template>
      </template>
    </section>

    <details>
      <summary>Inline suggestions</summary>
      <InlineSettings prefix="panel-inline" />
    </details>
  </div>
</template>

<style scoped>
.ai {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}

.modes {
  display: flex;
  flex-wrap: wrap;
  gap: 2px;
}

.modes [aria-pressed="true"] {
  background: var(--accent-soft);
  color: var(--text);
}

.reply {
  display: flex;
  flex-direction: column;
  gap: 6px;
  border-top: 1px solid var(--border);
  padding-top: 8px;
}

textarea {
  resize: vertical;
}

.text {
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

pre {
  margin: 0;
  padding: 8px;
  background: var(--bg);
  border: 1px solid var(--border);
  border-radius: 6px;
  white-space: pre-wrap;
  overflow-wrap: anywhere;
}

.wrap {
  flex-wrap: wrap;
}

.warn {
  color: var(--warning);
}

details {
  border-top: 1px solid var(--border);
  padding-top: 8px;
}

summary {
  cursor: pointer;
  margin-bottom: 6px;
}
</style>
