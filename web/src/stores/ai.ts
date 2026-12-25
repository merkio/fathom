// The AI assistant (`client-core`'s `ai.rs` and `presenter/assistant.rs`): provider and model,
// asking, what would be sent, the streamed reply, and putting SQL into the editor. Nothing here
// ever runs SQL.
import type {
  AiAsk,
  AiSettings,
  AiTask,
  AssistReply,
  ChatMessage,
  ModelInfo,
  PromptPreview,
  Result,
  StatementKind,
} from "@protocol";
import { defineStore } from "pinia";
import { computed, ref, shallowRef } from "vue";
import { useConnections } from "./connections";
import { useLayout } from "./layout";
import { useServer } from "./server";
import { newCompletion } from "./types";
import { useWorkspace } from "./workspace";

export type AiMode = "Generate" | "Explain" | "Optimize" | "Fix" | "Chat";
export const AI_MODES: AiMode[] = ["Generate", "Explain", "Optimize", "Fix", "Chat"];
/** Whether the user types text for this mode (the others work on the editor's SQL). */
export const takesInput = (mode: AiMode) => mode === "Generate" || mode === "Chat";

/** At most this many result rows are ever shared with a provider, and only on request. */
export const MAX_SHARED_ROWS = 5;

export type RunState =
  | { kind: "streaming" }
  | { kind: "done"; reply: AssistReply }
  | { kind: "failed"; error: string };

export interface Run {
  id: number;
  mode: AiMode;
  /** What the user asked, for display and for the chat history. */
  prompt: string;
  /** The reply as it streams in. */
  text: string;
  state: RunState;
}

export type Models =
  | { kind: "notLoaded" }
  | { kind: "loading" }
  | { kind: "ready"; models: ModelInfo[] }
  | { kind: "failed"; error: string };

export interface Provider {
  id: string;
  needsKey: boolean;
  /** Whether a key is stored (the key itself is never sent back). */
  keySet: boolean | null;
  models: Models;
}

const RISK: StatementKind[] = ["Read", "Write", "Ddl", "Admin", "Unknown"];

/** The most dangerous kind present (`SafetyReport::overall`), or `null` for none. */
export function overallKind(statements: StatementKind[]): StatementKind | null {
  return statements.reduce<StatementKind | null>(
    (worst, k) => (worst === null || RISK.indexOf(k) > RISK.indexOf(worst) ? k : worst),
    null,
  );
}

export const BADGES: Record<StatementKind, string> = {
  Read: "READ",
  Write: "WRITE",
  Ddl: "DDL",
  Admin: "ADMIN",
  Unknown: "UNPARSEABLE",
};

export const useAi = defineStore("ai", () => {
  const mode = ref<AiMode>("Generate");
  const input = ref("");
  /** Share a few result rows with the next request only. Resets after every request. */
  const includeRows = ref(false);
  /** Typed into the key field; cleared as soon as it is saved. */
  const apiKeyInput = ref("");
  const run = ref<Run | null>(null);
  const chat = ref<ChatMessage[]>([]);
  const preview = shallowRef<PromptPreview | null>(null);
  const providers = ref<Provider[]>([]);
  const settings = ref<AiSettings>({ provider: null, model: null });
  let nextId = 1;

  const provider = (id: string | null) => providers.value.find((p) => p.id === id);
  const selectedProvider = computed(() => provider(settings.value.provider));
  const streaming = computed(() => run.value?.state.kind === "streaming");

  /** The providers the server has; what is known about them is kept across reconnects. */
  function setProviders(list: [string, boolean][]): void {
    providers.value = list.map(([id, needsKey]) => ({
      id,
      needsKey,
      keySet: needsKey ? false : null,
      models: provider(id)?.models ?? { kind: "notLoaded" },
    }));
  }

  /** The provider and model to use, or why none can be used yet. */
  function ready(): { provider: string; model: string } | { error: string } {
    const { provider: id, model } = settings.value;
    if (id === null) return { error: "Choose an AI provider in the AI settings first." };
    if (model === null) return { error: "Choose a model in the AI settings first." };
    const state = provider(id);
    if (state?.needsKey && state.keySet !== true) {
      return { error: `Add an API key for ${id} in the AI settings first.` };
    }
    return { provider: id, model };
  }

  function listModels(id: string): void {
    const state = provider(id);
    if (useServer().send({ ListModels: id }) && state && state.models.kind !== "ready") {
      state.models = { kind: "loading" };
    }
  }

  /** A new provider: the model belonged to the previous one. */
  function selectProvider(id: string): void {
    const state = provider(id);
    if (!state || settings.value.provider === id) return;
    settings.value = { provider: id, model: null };
    state.models = { kind: "loading" };
    const server = useServer();
    server.send({ ListModels: id });
    server.send({ LoadApiKeyStatus: id });
    server.send({ SaveAiSettings: { ...settings.value } });
  }

  function selectModel(model: string): void {
    settings.value = { ...settings.value, model };
    useServer().send({ SaveAiSettings: { ...settings.value } });
  }

  function refreshModels(): void {
    const id = settings.value.provider;
    if (id !== null) useServer().send({ ListModels: id });
  }

  /** Sends the typed API key to the server's secret store and forgets it. */
  function saveKey(): void {
    const id = settings.value.provider;
    const key = apiKeyInput.value.trim();
    if (id === null || !key) return;
    apiKeyInput.value = "";
    useServer().send({ SaveApiKey: { provider: id, key } });
  }

  function clearKey(): void {
    const id = settings.value.provider;
    if (id !== null) useServer().send({ ClearApiKey: id });
  }

  /**
   * The request for the selected tab. Everything that would leave the machine is assembled here:
   * the schema (metadata), the user's text, and result rows only if the user ticked the box for
   * this request.
   */
  function buildAsk(of: AiMode): AiAsk | { error: string } {
    const chosen = ready();
    if ("error" in chosen) return chosen;
    const workspace = useWorkspace();
    const tab = workspace.selectedTab();
    if (!tab) return { error: "Open a query tab first." };
    const open = workspace.openOf(tab.session);
    if (!open) return { error: "The database of this tab is not open yet." };
    const driver = useConnections().find(open.connection)?.driver_kind;
    if (driver === undefined) {
      return { error: "The connection of this tab is no longer in the list." };
    }
    if (open.schema.kind !== "ready") {
      return { error: "The schema is still loading; try again in a moment." };
    }
    const editor = tab.text.trim();
    const typed = input.value.trim();

    let task: AiTask;
    if (of === "Generate") {
      if (!typed) return { error: "Describe the query you want first." };
      task = { Generate: { question: typed, current_sql: editor || null } };
    } else if (of === "Explain" || of === "Optimize") {
      if (!editor) return { error: "Write or paste some SQL in the editor first." };
      task = of === "Explain" ? { Explain: { sql: editor } } : { Optimize: { sql: editor } };
    } else if (of === "Fix") {
      if (tab.state.kind !== "failed") {
        return { error: "Nothing to fix: the last run of this tab did not fail." };
      }
      task = { Fix: { sql: tab.executed, error: tab.state.error } };
    } else {
      if (!typed) return { error: "Type a message first." };
      task = { Chat: { history: [...chat.value], question: typed } };
    }

    // Row data is shared only on explicit, per-request opt-in, and only a few rows.
    const sample =
      includeRows.value && tab.state.kind === "done" && tab.state.result.columns.length
        ? { ...tab.state.result, rows: tab.state.result.rows.slice(0, MAX_SHARED_ROWS) }
        : null;

    return {
      id: nextId++,
      provider: chosen.provider,
      model: chosen.model,
      driver,
      schema: open.schema.value,
      task,
      sample_rows: sample,
    };
  }

  /** Starts a request. The reply only ever lands here; SQL reaches the editor on "Insert". */
  function ask(of: AiMode): void {
    if (streaming.value) return;
    const server = useServer();
    const built = buildAsk(of);
    if ("error" in built) {
      server.error(built.error);
      return;
    }
    const task = built.task;
    const prompt =
      "Generate" in task
        ? task.Generate.question
        : "Chat" in task
          ? task.Chat.question
          : "Explain" in task
            ? "Explain the SQL in the editor"
            : "Optimize" in task
              ? "Optimize the SQL in the editor"
              : "Fix the failed query";
    if (!server.send({ AiAsk: built })) return;
    preview.value = null;
    run.value = { id: built.id, mode: of, prompt, text: "", state: { kind: "streaming" } };
    if (takesInput(of)) input.value = "";
    // Sharing rows never carries over to the next request.
    includeRows.value = false;
  }

  /** Asks for the exact prompt a request would send, without sending it to the provider. */
  function showPreview(of: AiMode): void {
    const built = buildAsk(of);
    if ("error" in built) useServer().error(built.error);
    else useServer().send({ AiPreview: built });
  }

  function closePreview(): void {
    preview.value = null;
  }

  function stop(): void {
    if (run.value?.state.kind === "streaming") useServer().send({ AiStop: run.value.id });
  }

  /** One click from a failed query. */
  function fixLastError(): void {
    mode.value = "Fix";
    showPanel();
    ask("Fix");
  }

  /** Puts the reply's SQL into the selected editor tab. It is never run. */
  function insertSql(replace: boolean): void {
    if (run.value?.state.kind !== "done") return;
    const sql = run.value.state.reply.sql;
    const tab = useWorkspace().selectedTab();
    if (sql === null || !tab) return;
    tab.text = replace || !tab.text.trim() ? sql : `${tab.text.trimEnd()}\n\n${sql}`;
    tab.completion = newCompletion();
  }

  function dismiss(): void {
    if (!streaming.value) run.value = null;
  }

  function clearChat(): void {
    chat.value = [];
    if (run.value?.mode === "Chat" && !streaming.value) run.value = null;
  }

  /** Shows the side panel on the AI tab (provider, model and key live there). */
  function showPanel(): void {
    const layout = useLayout();
    layout.sideTab = "ai";
    if (!layout.prefs.side_panel) layout.toggle("side_panel");
  }

  function onText(id: number, text: string): void {
    const r = run.value;
    if (r?.id === id && r.state.kind === "streaming") r.text += text;
  }

  function onFinished(id: number, result: Result<AssistReply, string>): void {
    if ("Err" in result) useServer().error(`AI request failed: ${result.Err}`);
    const r = run.value;
    if (r?.id !== id) return;
    if ("Err" in result) {
      r.state = { kind: "failed", error: result.Err };
      return;
    }
    if (r.mode === "Chat") {
      chat.value.push({ role: "User", content: r.prompt }, { role: "Assistant", content: result.Ok.text });
    }
    r.state = { kind: "done", reply: result.Ok };
  }

  function onPreview(found: PromptPreview): void {
    preview.value = found;
  }

  function onSettings(result: Result<AiSettings, string>): void {
    if ("Err" in result) return;
    const id = result.Ok.provider;
    if (id !== null && provider(id)) {
      settings.value = { ...result.Ok };
      listModels(id);
    }
  }

  function onKeyStatus(id: string, set: boolean | null): void {
    const state = provider(id);
    if (state) state.keySet = set;
  }

  function onModels(id: string, result: Result<ModelInfo[], string>): void {
    const state = provider(id);
    if (!state) return;
    state.models =
      "Ok" in result ? { kind: "ready", models: result.Ok } : { kind: "failed", error: result.Err };
  }

  /** The server is gone, and with it the running request. */
  function connectionLost(): void {
    if (run.value?.state.kind === "streaming") {
      run.value.state = { kind: "failed", error: "The connection to the server was lost." };
    }
    for (const p of providers.value) if (p.models.kind === "loading") p.models = { kind: "notLoaded" };
  }

  return {
    mode,
    input,
    includeRows,
    apiKeyInput,
    run,
    chat,
    preview,
    providers,
    settings,
    provider,
    selectedProvider,
    streaming,
    setProviders,
    ready,
    listModels,
    selectProvider,
    selectModel,
    refreshModels,
    saveKey,
    clearKey,
    buildAsk,
    ask,
    showPreview,
    closePreview,
    stop,
    fixLastError,
    insertSql,
    dismiss,
    clearChat,
    showPanel,
    onText,
    onFinished,
    onPreview,
    onSettings,
    onKeyStatus,
    onModels,
    connectionLost,
  };
});
