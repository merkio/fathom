<script setup lang="ts">
// CodeMirror drawing one tab's SQL. What to suggest, when the popup shows and what Enter and Tab
// do are the completion store's rules (the desktop's); this file translates keys and draws.
import { defaultKeymap, history, historyKeymap, insertTab } from "@codemirror/commands";
import { EditorState, Prec } from "@codemirror/state";
import { EditorView, keymap, lineNumbers, placeholder } from "@codemirror/view";
import type { Diagnostic, SignatureHelp, Suggestion, SuggestionKind } from "@protocol";
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, watch } from "vue";
import { ghost, highlighting, marks, setGhost, setMarks } from "@/lib/sqlDecorations";
import { shownText, useCompletion } from "@/stores/completion";
import { dialectEngine } from "@/stores/engines";
import { useInline } from "@/stores/inline";
import { useKeys } from "@/stores/keys";
import { useLayout } from "@/stores/layout";
import { useServer } from "@/stores/server";
import { useUi } from "@/stores/ui";
import { useWorkspace } from "@/stores/workspace";

const props = defineProps<{ tab: number }>();
const completion = useCompletion();
const inline = useInline();
const keys = useKeys();
const workspace = useWorkspace();
const layout = useLayout();
const server = useServer();
const ui = useUi();

const host = ref<HTMLElement | null>(null);
const list = shallowRef<Suggestion[]>([]);
const hint = ref<string | null>(null);
const signature = shallowRef<SignatureHelp | null>(null);
const problems = shallowRef<Diagnostic[]>([]);
const anchor = ref({ left: 0, top: 0, bottom: 0 });

const selected = computed(() => workspace.tab(props.tab)?.completion.selected ?? 0);

let view: EditorView | null = null;
/** Each tab keeps its own undo history and cursor. */
const states = new Map<number, EditorState>();
let drawn = props.tab;
let lastCursor = new Map<number, number>();

const head = () => view?.state.selection.main.head ?? 0;

function select(range: { start: number; end: number }): void {
  view?.dispatch({ selection: { anchor: range.start, head: range.end }, scrollIntoView: true });
}

function accept(suggestion: Suggestion): void {
  if (!view) return;
  const { start, end } = suggestion.range;
  const cursor = completion.accept(props.tab, suggestion);
  if (cursor === null) return;
  const range = suggestion.placeholders.length
    ? (completion.placeholder(props.tab) ?? { start: cursor, end: cursor })
    : { start: cursor, end: cursor };
  view.dispatch({
    changes: { from: start, to: end, insert: suggestion.text },
    selection: { anchor: range.start, head: range.end },
    userEvent: "input.complete",
    scrollIntoView: true,
  });
  view.focus();
}

let waiting: ReturnType<typeof setTimeout> | undefined;
/** Drives the inline suggestions' quiet period, and draws the one for the cursor. */
function suggest(): void {
  clearTimeout(waiting);
  if (!view || drawn !== props.tab || !workspace.tab(props.tab)) return;
  const at = head();
  const focused = view.hasFocus && view.state.selection.main.empty;
  const wake = inline.tick(Date.now(), props.tab, at, focused, list.value.length > 0);
  if (wake !== null) waiting = setTimeout(suggest, wake);
  draw();
}

function draw(): void {
  if (!view || drawn !== props.tab) return;
  const at = head();
  const found = inline.ghostFor(props.tab, at);
  view.dispatch({ effects: setGhost.of(found ? { at, text: found.text } : null) });
}

/** Recomputes the popup, hint, signature and underlines for the cursor. */
function refresh(): void {
  if (!view || drawn !== props.tab || !workspace.tab(props.tab)) return;
  const at = head();
  const focused = view.hasFocus;
  list.value = focused ? completion.popup(props.tab, at) : [];
  hint.value = focused ? completion.popupHint(props.tab, at) : null;
  signature.value = focused ? completion.signatureHelp(props.tab, at) : null;
  problems.value = completion.diagnostics(props.tab, focused ? at : (lastCursor.get(props.tab) ?? at));
  view.dispatch({
    effects: setMarks.of({ diagnostics: problems.value, stops: completion.placeholders(props.tab) }),
  });
  const coords = view.coordsAtPos(at);
  if (coords) anchor.value = { left: coords.left, top: coords.top, bottom: coords.bottom };
  const content = view.contentDOM;
  if (list.value.length) {
    content.setAttribute("aria-controls", "completion-list");
    content.setAttribute("aria-activedescendant", `completion-${selected.value}`);
  } else {
    content.removeAttribute("aria-controls");
    content.removeAttribute("aria-activedescendant");
  }
  suggest();
}

let queued = false;
/** After the current CodeMirror update, which may not be changed from inside. */
function later(): void {
  if (queued) return;
  queued = true;
  queueMicrotask(() => {
    queued = false;
    refresh();
    void nextTick(() => {
      document.getElementById(`completion-${selected.value}`)?.scrollIntoView({ block: "nearest" });
    });
  });
}

function noteCursor(state: EditorState): void {
  const at = state.selection.main.head;
  lastCursor.set(drawn, at);
  const line = state.doc.lineAt(at);
  ui.cursors.set(drawn, { line: line.number, column: Array.from(line.text.slice(0, at - line.from)).length + 1 });
}

/** Moves the highlight, or lets the key move the cursor. */
function move(delta: number): boolean {
  if (!list.value.length) return false;
  completion.moveSelection(props.tab, delta, list.value.length);
  later();
  return true;
}

/** Run and "show suggestions" are the configured shortcuts. */
const shortcuts = Prec.highest(
  EditorView.domEventHandlers({
    keydown(event) {
      if (keys.matches("autocomplete", event)) {
        completion.requestPopup(props.tab, head());
        later();
      } else if (keys.matches("run_query", event)) {
        workspace.run(props.tab);
      } else {
        return false;
      }
      event.preventDefault();
      return true;
    },
  }),
);

const bindings = Prec.highest(
  keymap.of([
    { key: "ArrowDown", run: () => move(1) },
    { key: "ArrowUp", run: () => move(-1) },
    {
      key: "Enter",
      run: () => {
        // Enter is a new line unless the user asked for a suggestion.
        const chosen = list.value[selected.value];
        if (!chosen || !completion.enterAccepts(props.tab, head())) return false;
        accept(chosen);
        return true;
      },
    },
    {
      key: "Tab",
      run: (editor) => {
        const chosen = list.value[selected.value];
        if (chosen) {
          accept(chosen);
          return true;
        }
        const suggested = inline.ghostFor(props.tab, head());
        if (suggested) {
          const at = head();
          const cursor = inline.accept(props.tab, at);
          if (cursor !== null) {
            editor.dispatch({
              changes: { from: at, insert: suggested.text },
              selection: { anchor: cursor },
              userEvent: "input.complete",
              scrollIntoView: true,
            });
          }
          return true;
        }
        if (completion.placeholder(props.tab)) {
          const next = completion.nextPlaceholder(props.tab, false);
          if (next) select(next);
          later();
          return true;
        }
        return insertTab(editor);
      },
      shift: () => {
        if (!completion.placeholder(props.tab)) return false;
        const previous = completion.nextPlaceholder(props.tab, true);
        if (previous) select(previous);
        later();
        return true;
      },
    },
    {
      // When there is nothing to close, Esc is CodeMirror's: the next Tab leaves the editor.
      key: "Escape",
      run: () => {
        if (list.value.length || hint.value) completion.dismiss(props.tab, head());
        else if (completion.placeholder(props.tab)) completion.cancelPlaceholders(props.tab);
        else if (signature.value) completion.dismiss(props.tab, head());
        else if (inline.ghostFor(props.tab, head())) inline.hide();
        else return false;
        later();
        return true;
      },
    },
  ]),
);

function createState(id: number): EditorState {
  const tab = workspace.tab(id)!;
  const highlight = (sql: string) =>
    dialectEngine(workspace.dialectOf(workspace.tab(id)?.connection ?? "")).highlight(sql);
  return EditorState.create({
    doc: tab.text,
    extensions: [
      shortcuts,
      bindings,
      lineNumbers(),
      history(),
      keymap.of([...defaultKeymap, ...historyKeymap]),
      placeholder("SELECT ..."),
      EditorView.lineWrapping,
      highlighting(highlight),
      marks,
      ghost,
      EditorView.contentAttributes.of({
        "aria-label": "SQL editor",
        "aria-autocomplete": "list",
        "aria-describedby": "editor-hint",
        spellcheck: "false",
        autocapitalize: "off",
      }),
      EditorView.updateListener.of((update) => {
        const current = workspace.tab(drawn);
        if (!current) return;
        if (update.docChanged) {
          current.text = update.state.doc.toString();
          completion.syncPlaceholders(drawn, update.state.selection.main.head);
        }
        if (update.selectionSet && !update.docChanged) {
          completion.syncPlaceholders(drawn, update.state.selection.main.head);
        }
        if (update.docChanged || update.selectionSet) noteCursor(update.state);
        if (update.docChanged || update.selectionSet || update.focusChanged) later();
      }),
    ],
  });
}

function show(id: number): void {
  if (!view) return;
  if (workspace.tab(drawn)) states.set(drawn, view.state);
  drawn = id;
  for (const known of [...states.keys()]) if (!workspace.tab(known)) states.delete(known);
  view.setState(states.get(id) ?? createState(id));
  sync();
  noteCursor(view.state);
  later();
}

/** Takes text that changed elsewhere (history, a saved query, a table opened). */
function sync(): void {
  const text = workspace.tab(drawn)?.text;
  if (!view || text === undefined || text === view.state.doc.toString()) return;
  view.dispatch({
    changes: { from: 0, to: view.state.doc.length, insert: text },
    selection: { anchor: text.length },
  });
}

onMounted(() => {
  view = new EditorView({ state: createState(props.tab), parent: host.value! });
  noteCursor(view.state);
  later();
});
onBeforeUnmount(() => {
  clearTimeout(waiting);
  // Nothing is asked for an editor that is gone.
  inline.tick(Date.now(), props.tab, 0, false, false);
  view?.destroy();
  view = null;
});

watch(() => props.tab, show);
watch(() => inline.ghost, draw);
watch(() => inline.settings, suggest);
watch(() => workspace.tab(props.tab)?.text, sync);
// The schema arrived, the database changed or a setting did.
watch(
  () => [server.generation, layout.prefs.diagnostics, layout.prefs.table_aliases],
  later,
);

const TAGS: Record<SuggestionKind, string> = {
  Keyword: "kw",
  Function: "fn",
  Schema: "sch",
  Table: "tbl",
  View: "view",
  Column: "col",
  Join: "join",
  Inline: "ai",
  Cte: "cte",
  Alias: "name",
  Snippet: "snip",
  Expand: "*",
  Type: "type",
  Name: "word",
};

/** A text cut into plain and matched (or current) pieces. */
function pieces(text: string, ranges: { start: number; end: number }[]) {
  const out: { text: string; on: boolean }[] = [];
  let at = 0;
  for (const r of ranges) {
    if (r.start < at || r.end > text.length) continue;
    out.push({ text: text.slice(at, r.start), on: false }, { text: text.slice(r.start, r.end), on: true });
    at = r.end;
  }
  out.push({ text: text.slice(at), on: false });
  return out.filter((p) => p.text);
}

const short = (detail: string) => (detail.length > 48 ? `${detail.slice(0, 48)}...` : detail);

const popupStyle = computed(() => {
  const below = window.innerHeight - anchor.value.bottom;
  const left = `${Math.max(8, Math.min(anchor.value.left, window.innerWidth - 540))}px`;
  return below < 280 && anchor.value.top > below
    ? { left, bottom: `${window.innerHeight - anchor.value.top + 2}px` }
    : { left, top: `${anchor.value.bottom + 2}px` };
});

const signatureStyle = computed(() => ({
  left: `${Math.max(8, Math.min(anchor.value.left, window.innerWidth - 540))}px`,
  bottom: `${window.innerHeight - anchor.value.top + 2}px`,
}));

const active = computed(() => {
  const help = signature.value;
  const range = help && help.active !== null ? help.params[help.active] : undefined;
  return help ? pieces(help.label, range ? [range] : []) : [];
});
</script>

<template>
  <div class="editor">
    <div ref="host" class="host" />
    <p id="editor-hint" class="sr-only">
      Press {{ keys.hint("autocomplete") }} for suggestions. Press Escape, then Tab, to leave the editor. Tab also
      accepts an inline suggestion.
    </p>
    <p class="sr-only" aria-live="polite">
      {{ problems.map((d) => d.message).join(". ") }}
    </p>
      <div v-if="signature" class="floating signature" :style="signatureStyle" role="status">
        <span v-for="(p, i) in active" :key="i" :class="{ marked: p.on }">{{ p.text }}</span>
      </div>
      <div v-if="list.length || hint" class="floating popup" :style="popupStyle">
        <ul v-if="list.length" id="completion-list" role="listbox" aria-label="Suggestions">
          <li
            v-for="(s, i) in list"
            :id="`completion-${i}`"
            :key="`${s.kind}:${shownText(s)}:${i}`"
            role="option"
            :aria-selected="i === selected"
            :title="s.detail ?? undefined"
            @mousedown.prevent="accept(s)"
          >
            <span class="kind">{{ TAGS[s.kind] }}</span>
            <span class="name">
              <span v-for="(p, j) in pieces(shownText(s), s.matches)" :key="j" :class="{ marked: p.on }">{{
                p.text
              }}</span>
            </span>
            <span v-if="s.detail" class="what">{{ short(s.detail) }}</span>
          </li>
        </ul>
        <p v-if="list[selected]?.doc" class="doc">{{ list[selected]!.doc }}</p>
        <p v-if="hint" class="doc" role="status">{{ hint }}</p>
      </div>
  </div>
</template>

<style scoped>
.editor {
  position: relative;
  height: 100%;
  min-height: 0;
}

.host {
  height: 100%;
  overflow: hidden;
}

.host :deep(.cm-editor) {
  height: 100%;
  background: var(--bg);
  color: var(--text);
}

.host :deep(.cm-editor.cm-focused) {
  outline: none;
}

.host :deep(.cm-scroller) {
  font: 13px/1.6 "JetBrains Mono", ui-monospace, monospace;
}

.host :deep(.cm-content) {
  padding: 8px 0;
  caret-color: var(--text);
}

.host :deep(.cm-cursor) {
  border-left-color: var(--text);
}

.host :deep(.cm-gutters) {
  background: var(--bg);
  color: var(--text-muted);
  border: 0;
  min-width: 40px;
  justify-content: flex-end;
}

.host :deep(.cm-content ::selection),
.host :deep(.cm-line::selection) {
  background: var(--accent-soft);
}

.host :deep(.cm-placeholder) {
  color: var(--text-muted);
}

.host :deep(.sql-keyword) {
  color: var(--sql-keyword);
}

.host :deep(.sql-function) {
  color: var(--sql-function);
}

.host :deep(.sql-string) {
  color: var(--sql-string);
}

.host :deep(.sql-number) {
  color: var(--sql-number);
}

.host :deep(.sql-comment) {
  color: var(--sql-comment);
}

.host :deep(.sql-unknown) {
  text-decoration: underline wavy var(--danger);
  text-underline-offset: 3px;
}

.host :deep(.sql-ghost) {
  color: var(--text-muted);
  font-style: italic;
  white-space: pre-wrap;
}

.host :deep(.sql-stop) {
  outline: 1px solid var(--accent);
  border-radius: 2px;
}

.floating {
  position: fixed;
  z-index: 40;
  background: var(--bg);
  border: 1px solid var(--border-strong);
  border-radius: 8px;
  box-shadow: var(--shadow);
  font: 12.5px "JetBrains Mono", ui-monospace, monospace;
}

.signature {
  padding: 4px 8px;
  max-width: 520px;
}

.popup {
  width: max-content;
  min-width: 260px;
  max-width: 520px;
  padding: 4px;
}

ul {
  list-style: none;
  margin: 0;
  padding: 0;
  max-height: 220px;
  overflow: auto;
}

li {
  display: flex;
  align-items: baseline;
  gap: 8px;
  padding: 2px 6px;
  border-radius: 4px;
  white-space: nowrap;
  cursor: pointer;
}

li[aria-selected="true"] {
  background: var(--accent-soft);
}

.kind {
  width: 4ch;
  color: var(--text-muted);
  flex: none;
}

li[aria-selected="true"] .kind,
li[aria-selected="true"] .what {
  color: var(--text);
}

.marked {
  color: var(--accent-text);
  text-decoration: underline;
}

.what {
  margin-left: auto;
  padding-left: 12px;
  color: var(--text-muted);
  overflow: hidden;
  text-overflow: ellipsis;
}

.doc {
  border-top: 1px solid var(--border);
  padding: 4px 6px 2px;
  color: var(--text-muted);
  white-space: pre-wrap;
  font-family: "Inter Variable", system-ui, sans-serif;
}

.doc:first-child {
  border-top: 0;
}
</style>
