// Saved interface preferences (`presenter/prefs.rs`) and which databases the explorer shows
// (`presenter/instances.rs`). Hiding a database only changes the explorer.
import type { DatabaseInfo, Result, ThemePreference, UiPrefs } from "@protocol";
import { defineStore } from "pinia";
import { ref } from "vue";
import { useConnections } from "./connections";
import { useServer } from "./server";
import { schemasOf, useWorkspace, type DatabaseNode } from "./workspace";

export const DEFAULT_PREFS: UiPrefs = {
  theme: "System",
  explorer: true,
  results: true,
  side_panel: false,
  all_databases: false,
  table_aliases: true,
  diagnostics: true,
};

export type InstanceTab = "databases" | "connection";

export interface InstancesState {
  selected: string | null;
  tab: InstanceTab;
  search: string;
  /** The databases ticked in the dialog (not saved until "Save visibility"). */
  checked: Set<string>;
}

export interface DatabaseRow {
  name: string;
  tables: number;
  /** `tables` is known (a database that is not open cannot be counted). */
  counted: boolean;
}

export const useLayout = defineStore("layout", () => {
  const prefs = ref<UiPrefs>({ ...DEFAULT_PREFS });
  /** Saved explorer choices (connections without an entry show everything). */
  const visibility = ref(new Map<string, string[]>());
  const instances = ref<InstancesState | null>(null);
  /** What the side panel shows. */
  const sideTab = ref<"history" | "ai">("history");

  function save(): void {
    useServer().send({ SaveUiPrefs: { ...prefs.value } });
  }

  function setTheme(theme: ThemePreference): void {
    if (prefs.value.theme !== theme) {
      prefs.value.theme = theme;
      save();
    }
  }

  function toggle(
    field: "explorer" | "results" | "side_panel" | "all_databases" | "table_aliases" | "diagnostics",
  ): void {
    prefs.value[field] = !prefs.value[field];
    if (field === "table_aliases") useServer().generation += 1;
    save();
  }

  /** Hides the explorer and the side panel; the query and results stay. */
  function focusMode(): void {
    if (prefs.value.explorer || prefs.value.side_panel) {
      prefs.value = { ...prefs.value, explorer: false, side_panel: false };
      save();
    }
  }

  /** Theme, which databases are listed and how the editor behaves are not part of the layout. */
  function resetLayout(): void {
    const fresh = { ...prefs.value, explorer: true, results: true, side_panel: false };
    if (JSON.stringify(fresh) !== JSON.stringify(prefs.value)) {
      prefs.value = fresh;
      save();
    }
  }

  function onPrefs(result: Result<UiPrefs, string>): void {
    if ("Ok" in result) prefs.value = { ...result.Ok };
    else useServer().error(`Could not load layout settings: ${result.Err}`);
  }

  function onVisibility(connection: string, result: Result<string[] | null, string>): void {
    if ("Err" in result) useServer().error(`Could not load the explorer choice: ${result.Err}`);
    else if (result.Ok === null) visibility.value.delete(connection);
    else visibility.value.set(connection, result.Ok);
  }

  /**
   * The saved choice that applies, if any. On engines with isolated databases, older versions
   * saved schema names: when none is a database of the server, nothing counts as chosen.
   */
  function choice(connection: string): string[] | null {
    const saved = visibility.value.get(connection);
    if (!saved) return null;
    const workspace = useWorkspace();
    const listed = workspace.databases.get(connection);
    if (
      saved.length &&
      workspace.modelOf(connection) === "Isolated" &&
      listed &&
      !listed.some((d) => saved.includes(d.name))
    ) {
      return null;
    }
    return saved;
  }

  function isDatabaseVisible(connection: string, database: string): boolean {
    return choice(connection)?.includes(database) ?? true;
  }

  /** The databases of an open connection the dialog lets the user choose from. */
  function databasesOf(connection: string): DatabaseRow[] {
    const workspace = useWorkspace();
    const sessions = workspace.sessionsOf(connection);
    const mode = workspace.modelOf(connection);
    const listed = workspace.databases.get(connection);
    const trees = sessions.flatMap((o) =>
      o.schema.kind === "ready" ? [{ database: o.database, tree: o.schema.value }] : [],
    );
    const count = (name: string) => (tables: number) => ({ name, tables, counted: true });
    if (mode !== "Single" && listed) {
      // A shared engine's tree omits empty databases.
      const empty = mode === "Shared" && trees.length > 0;
      return listed
        .filter((d: DatabaseInfo) => d.accessible && !d.system)
        .map((d) => {
          let tables: number | null = null;
          for (const { database, tree } of trees) {
            // A session of an isolated engine only knows its own database.
            if (mode === "Isolated") {
              if (database === d.name) {
                tables = schemasOf(tree).reduce((n, s) => n + s.tables.length, 0);
              }
            } else {
              tables = schemasOf(tree).find((s) => s.name === d.name)?.tables.length ?? null;
            }
            if (tables !== null) break;
          }
          return { name: d.name, tables: tables ?? 0, counted: tables !== null || empty };
        });
    }
    // An isolated engine's choice is between databases, never one session's schemas.
    if (mode === "Isolated") return [];
    const first = sessions[0];
    if (!first || first.schema.kind !== "ready") return [];
    return schemasOf(first.schema.value).map((s) => count(s.name)(s.tables.length));
  }

  function initialChecked(connection: string): Set<string> {
    return new Set(choice(connection) ?? databasesOf(connection).map((d) => d.name));
  }

  /**
   * The databases under an open connection, or `null` when the explorer shows schemas directly
   * (single-database engines, or the list is not known).
   */
  function explorerDatabases(connection: string): DatabaseNode[] | null {
    const workspace = useWorkspace();
    const mode = workspace.modelOf(connection);
    const listed = workspace.databases.get(connection);
    if (mode === "Single" || !listed) return null;
    // An explicitly empty choice hides everything, system databases included.
    const hideAll = visibility.value.get(connection)?.length === 0;
    return listed
      .filter((d) =>
        d.system || !d.accessible
          ? prefs.value.all_databases && !hideAll
          : isDatabaseVisible(connection, d.name),
      )
      .map((d) => workspace.databaseNode(connection, mode, d));
  }

  function shownDatabases(connection: string): [number, number] | null {
    const all = databasesOf(connection);
    if (!all.length) return null;
    return [all.filter((d) => isDatabaseVisible(connection, d.name)).length, all.length];
  }

  /**
   * A database Fathom has just made (a restore into a new one) joins the saved choice, or the
   * explorer would hide what the user asked for. Called while the list is still the one from
   * before. An explicitly empty choice hides everything and stays.
   */
  function showNewDatabase(connection: string, database: string): void {
    const listed = useWorkspace().databases.get(connection);
    const saved = visibility.value.get(connection);
    if (!listed || listed.some((d) => d.name === database)) return;
    if (!saved?.length || saved.includes(database)) return;
    const visible = [...saved, database];
    visibility.value.set(connection, visible);
    useServer().send({ SaveVisibility: { connection, visible } });
  }

  function openInstances(select: string | null): void {
    const first = select ?? useConnections().list[0]?.id ?? null;
    instances.value = { selected: null, tab: "databases", search: "", checked: new Set() };
    if (first !== null) selectInstance(first);
  }

  function closeInstances(): void {
    instances.value = null;
  }

  function selectInstance(connection: string): void {
    const checked = initialChecked(connection);
    if (instances.value) {
      instances.value.selected = connection;
      instances.value.search = "";
      instances.value.checked = checked;
    }
  }

  /**
   * The dialog opened while there was nothing to list yet (right after "Connect & choose
   * databases"): now that there is, tick what would have been ticked.
   */
  function tickUnlisted(connection: string): void {
    const state = instances.value;
    if (state?.selected === connection && !state.checked.size) {
      state.checked = initialChecked(connection);
    }
  }

  /**
   * The dialog opened before the list arrived, ticking a saved choice that turns out not to
   * apply: tick everything, unless the user has changed the ticks meanwhile.
   */
  function retickInstances(connection: string): void {
    const state = instances.value;
    const saved = visibility.value.get(connection);
    const untouched =
      !!saved?.length &&
      state?.selected === connection &&
      state.checked.size === new Set(saved).size &&
      saved.every((name) => state.checked.has(name));
    if (state && untouched && useWorkspace().modelOf(connection) === "Isolated") {
      state.checked = initialChecked(connection);
    }
  }

  function visibleRows(): DatabaseRow[] {
    const state = instances.value;
    if (!state || state.selected === null) return [];
    const needle = state.search.trim().toLowerCase();
    return databasesOf(state.selected).filter(
      (d) => !needle || d.name.toLowerCase().includes(needle),
    );
  }

  function toggleDatabase(name: string): void {
    const checked = instances.value?.checked;
    if (checked && !checked.delete(name)) checked.add(name);
  }

  function selectAllDatabases(): void {
    const names = visibleRows().map((d) => d.name);
    for (const name of names) instances.value?.checked.add(name);
  }

  function refreshInstanceDatabases(): void {
    const workspace = useWorkspace();
    const connection = instances.value?.selected;
    const session = connection ? workspace.sessionsOf(connection)[0]?.session : undefined;
    if (session !== undefined) {
      workspace.refreshSchema(session);
      workspace.loadDatabases(session);
    }
  }

  function saveVisibility(): void {
    const state = instances.value;
    instances.value = null;
    if (!state || state.selected === null) return;
    const connection = state.selected;
    // Keep the server's order, and ticks for databases that are not listed right now.
    const listed = databasesOf(connection).map((d) => d.name);
    const visible = [
      ...listed.filter((n) => state.checked.has(n)),
      ...[...state.checked].filter((n) => !listed.includes(n)).sort(),
    ];
    visibility.value.set(connection, visible);
    useServer().send({ SaveVisibility: { connection, visible } });
  }

  return {
    prefs,
    visibility,
    instances,
    setTheme,
    toggle,
    resetLayout,
    focusMode,
    sideTab,
    onPrefs,
    onVisibility,
    isDatabaseVisible,
    showNewDatabase,
    databasesOf,
    explorerDatabases,
    shownDatabases,
    openInstances,
    closeInstances,
    selectInstance,
    retickInstances,
    tickUnlisted,
    visibleRows,
    toggleDatabase,
    selectAllDatabases,
    refreshInstanceDatabases,
    saveVisibility,
  };
});
