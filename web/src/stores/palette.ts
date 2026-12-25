// The command palette (`presenter/palette.rs`): commands, switches, saved queries and tables.
// Choosing a table opens a tab with a `SELECT` for it and never runs it.
import type { ThemePreference } from "@protocol";
import { defineStore } from "pinia";
import { computed, ref } from "vue";
import { useAi } from "./ai";
import { useBackup } from "./backup";
import { useExport } from "./export";
import { useInline } from "./inline";
import { useJobs } from "./jobs";
import { useKeys, type Action } from "./keys";
import { useLayout } from "./layout";
import { useSaved } from "./saved";
import { useScripts } from "./scripts";
import { useStorage } from "./storage";
import { useUi } from "./ui";
import { schemasOf, useWorkspace } from "./workspace";

/** Tables shown for a query, so a large schema does not flood the list. */
const MAX_TABLE_RESULTS = 8;

export interface Item {
  id: string;
  section: string;
  title: string;
  subtitle: string;
  shortcut: string | null;
  /** `true` or `false` for switches. */
  toggle: boolean | null;
  run: () => void;
}

const words = (query: string) => query.toLowerCase().split(/\s+/).filter(Boolean);
const matches = (query: string, item: Item) => {
  const hay = `${item.title} ${item.subtitle}`.toLowerCase();
  return words(query).every((w) => hay.includes(w));
};
const titleMatches = (query: string, item: Item) =>
  words(query).every((w) => item.title.toLowerCase().includes(w));

export const usePalette = defineStore("palette", () => {
  const state = ref<{ query: string; selected: number } | null>(null);

  function commands(): Item[] {
    const keys = useKeys();
    const layout = useLayout();
    const ui = useUi();
    const inline = useInline();
    const item = (
      id: string,
      section: string,
      title: string,
      subtitle: string,
      run: () => void,
      shortcut: Action | null = null,
      toggle: boolean | null = null,
    ): Item => ({
      id,
      section,
      title,
      subtitle,
      run,
      shortcut: shortcut === null ? null : keys.hint(shortcut),
      toggle,
    });
    const w = "Workspace";
    const theme = (value: ThemePreference, title: string) =>
      item(`theme:${value}`, "Appearance", title, "", () => layout.setTheme(value), null, layout.prefs.theme === value);
    return [
      item("focus", w, "Enter focus mode", "Hide distractions. Keep your query and results.", () => layout.focusMode(), "focus_mode"),
      item("explorer", w, "Explorer", "Instances and schema tree", () => layout.toggle("explorer"), "toggle_explorer", layout.prefs.explorer),
      item("results", w, "Results panel", "The grid under the editor", () => layout.toggle("results"), "toggle_results", layout.prefs.results),
      item("inline", w, "Inline AI", "Suggestions while you type (needs a provider and model)", () => inline.setEnabled(!inline.settings.enabled), null, inline.settings.enabled),
      item("side", w, "Query history", "The panel with history and the AI assistant", () => layout.toggle("side_panel"), "toggle_side_panel", layout.prefs.side_panel),
      item("aliases", "Editor", "Table aliases in completion", "Add an alias to a table suggested after FROM or JOIN", () => layout.toggle("table_aliases"), null, layout.prefs.table_aliases),
      item("diagnostics", "Editor", "Underline unknown names", "Mark tables and columns that do not exist, and ambiguous ones", () => layout.toggle("diagnostics"), null, layout.prefs.diagnostics),
      item("new", w, "New query", "Open an empty tab on the current connection", () => useWorkspace().newQuery()),
      item("instances", w, "Database instances", "Choose which databases the explorer shows", () => layout.openInstances(null)),
      item("save", w, "Save query", "Keep this SQL under a name", () => useSaved().saveCurrent(), "save_query"),
      item("save-as", w, "Save query as...", "Save a copy under another name", () => useSaved().openDialog(true)),
      item("export", w, "Export results...", "Save the results as a file in an export destination", () => useExport().openDialog(), "export_data"),
      item("script-save", w, "Save to storage...", "Write this SQL as a .sql file to a storage", () => useScripts().openSave()),
      item("script-open", w, "Open from storage...", "Browse a storage for .sql files", () => useScripts().openBrowser()),
      item("jobs", w, "Export jobs", "Running and finished exports, backups and restores", () => (useJobs().open = true)),
      item("backup", w, "Back up databases...", "Save databases of the server to a storage", () => useBackup().openBackup()),
      item("restore", w, "Restore a backup...", "Restore from a storage, or delete a backup", () => useBackup().openRestore()),
      item("history", w, "Backup history", "The backups made through this server", () => useBackup().openHistory()),
      item("storage", w, "Storage connections", "Where exports can be written", () => useStorage().open()),
      item("ai", w, "AI assistant", "Generate, explain, optimise, fix and chat", () => useAi().showPanel(), "ask_ai"),
      item("reset", w, "Reset layout", "Explorer and results on, history and AI panel off", () => layout.resetLayout(), "reset_layout"),
      item("shortcuts", w, "Keyboard shortcuts", "See the key bindings", () => (ui.dialog = "shortcuts")),
      item("settings", w, "Settings", "Appearance, editor and AI", () => (ui.dialog = "settings")),
      theme("Light", "Theme: light"),
      theme("Dark", "Theme: dark"),
      theme("System", "Theme: follow the system"),
    ];
  }

  function found(query: string): Item[] {
    const items = commands().filter((it) => matches(query, it));
    // Matches in the title come before matches that are only in the description.
    items.sort((a, b) => Number(!titleMatches(query, a)) - Number(!titleMatches(query, b)));
    if (!query.trim()) return items;

    const saved = useSaved();
    const queries = saved.list
      .map(
        (q): Item => ({
          id: `saved:${q.id}`,
          section: "Saved queries",
          title: q.name,
          subtitle: q.text.split("\n")[0] ?? "",
          shortcut: null,
          toggle: null,
          run: () => saved.openSaved(q.id),
        }),
      )
      .filter((it) => matches(query, it));

    // The selected tab's session first: on a shared engine every session lists the same
    // tables, and each is shown once.
    const workspace = useWorkspace();
    const current = workspace.selectedTab()?.session ?? null;
    const sessions = [...workspace.open].sort(
      (a, b) => Number(a.session !== current) - Number(b.session !== current),
    );
    const seen = new Set<string>();
    const tables: Item[] = [];
    for (const o of sessions) {
      if (o.schema.kind !== "ready") continue;
      const database = o.dialect.databases === "Isolated" ? o.database : null;
      for (const schema of schemasOf(o.schema.value)) {
        for (const t of schema.tables) {
          const key = JSON.stringify([o.connection, database, schema.name, t.name]);
          if (seen.has(key)) continue;
          seen.add(key);
          const place = database === null ? o.name : `${o.name} / ${database}`;
          const it: Item = {
            id: `table:${key}`,
            section: "Tables",
            title: t.name,
            subtitle: `${schema.name} · ${place}`,
            shortcut: null,
            toggle: null,
            run: () => workspace.openTable(o.session, schema.name, t.name),
          };
          if (matches(query, it)) tables.push(it);
        }
      }
    }
    return [...items, ...queries.slice(0, MAX_TABLE_RESULTS), ...tables.slice(0, MAX_TABLE_RESULTS)];
  }

  const items = computed(() => (state.value ? found(state.value.query) : []));

  function open(): void {
    state.value = { query: "", selected: 0 };
  }

  function close(): void {
    state.value = null;
  }

  function setQuery(query: string): void {
    const s = state.value;
    if (s && s.query !== query) {
      s.query = query;
      s.selected = 0;
    }
  }

  /** Moves the highlight (wrapping) within the current results. */
  function move(delta: number): void {
    const n = items.value.length;
    if (state.value && n) state.value.selected = (((state.value.selected + delta) % n) + n) % n;
  }

  /** Runs an item (the highlighted one) and closes the palette. */
  function accept(item: Item | undefined = items.value[state.value?.selected ?? -1]): void {
    if (!item) return;
    state.value = null;
    item.run();
  }

  return { state, items, open, close, setQuery, move, accept };
});
