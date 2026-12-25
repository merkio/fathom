// Saved queries (`presenter/saved.rs`). Saving never runs anything.
import type { Result, SavedQuery } from "@protocol";
import { defineStore } from "pinia";
import { ref, shallowRef } from "vue";
import { useServer } from "./server";
import { unixLines, useWorkspace } from "./workspace";

export interface SaveDialog {
  tab: number;
  name: string;
  /** Save a new copy even if the tab is linked to a saved query. */
  asNew: boolean;
}

export const useSaved = defineStore("saved", () => {
  const list = shallowRef<SavedQuery[]>([]);
  const dialog = ref<SaveDialog | null>(null);
  /** A saved query the user asked to delete and has not confirmed yet. */
  const confirmDelete = ref<string | null>(null);

  const byId = (id: string | null) => list.value.find((q) => q.id === id);

  function isDirty(id: number): boolean {
    const t = useWorkspace().tab(id);
    return !!t && t.saved !== null && t.text !== t.savedText;
  }

  function send(tab: number, id: string | null, name: string): void {
    const t = useWorkspace().tab(tab);
    if (!t) return;
    useServer().send({
      SaveQuery: { tab, draft: { id, name, text: t.text, connection: t.connection } },
    });
  }

  function openDialog(asNew: boolean): void {
    const t = useWorkspace().selectedTab();
    if (!t) return;
    if (!t.text.trim()) {
      useServer().error("There is no SQL to save.");
      return;
    }
    dialog.value = { tab: t.id, name: byId(t.saved)?.name ?? "", asNew };
  }

  /** Ctrl+S: update the linked saved query, or ask for a name. */
  function saveCurrent(): void {
    const t = useWorkspace().selectedTab();
    if (!t) return;
    if (!t.text.trim()) {
      useServer().error("There is no SQL to save.");
      return;
    }
    const linked = byId(t.saved);
    if (linked) send(t.id, linked.id, linked.name);
    else openDialog(false);
  }

  function cancelDialog(): void {
    dialog.value = null;
  }

  function confirmSave(): void {
    const asked = dialog.value;
    if (!asked) return;
    if (!asked.name.trim()) {
      useServer().error("Give the query a name.");
      return;
    }
    const linked = useWorkspace().tab(asked.tab)?.saved ?? null;
    send(asked.tab, asked.asNew ? null : linked, asked.name);
  }

  function onQuerySaved(tab: number, result: Result<SavedQuery, string>): void {
    // The dialog stays open on failure so the name can be fixed.
    if ("Err" in result) {
      useServer().error(result.Err);
      return;
    }
    const q = result.Ok;
    list.value = [...list.value.filter((s) => s.id !== q.id), q].sort((a, b) =>
      a.name.toLowerCase() < b.name.toLowerCase() ? -1 : 1,
    );
    dialog.value = null;
    const t = useWorkspace().tab(tab);
    if (t) {
      t.saved = q.id;
      t.savedText = unixLines(q.text);
      t.title = q.name;
    }
    useServer().info(`Saved \`${q.name}\``);
  }

  function onSavedQueries(result: Result<SavedQuery[], string>): void {
    if ("Err" in result) {
      useServer().error(`Could not load saved queries: ${result.Err}`);
      return;
    }
    // A deleted query leaves its tabs open, just no longer linked.
    for (const t of useWorkspace().tabs) {
      if (t.saved !== null && !result.Ok.some((q) => q.id === t.saved)) t.saved = null;
    }
    list.value = result.Ok;
  }

  /** Opens a saved query in a tab. It is not run. */
  function openSaved(id: string): void {
    const workspace = useWorkspace();
    const q = byId(id);
    if (!q) return;
    const existing = workspace.tabs.find((t) => t.saved === id);
    if (existing) {
      workspace.select(existing.id);
      return;
    }
    const selected = workspace.selectedTab();
    const current =
      selected && (q.connection === null || q.connection === selected.connection)
        ? selected.session
        : null;
    const session =
      current ??
      workspace.open.find((o) => o.connection === q.connection)?.session ??
      selected?.session ??
      workspace.open[0]?.session ??
      null;
    if (session === null) {
      useServer().error("Connect to a database first, then open the query.");
      return;
    }
    const t = workspace.tab(workspace.newTab(session));
    if (t) {
      t.text = unixLines(q.text);
      t.saved = q.id;
      t.savedText = t.text;
      t.title = q.name;
    }
  }

  function requestDelete(id: string): void {
    if (byId(id)) confirmDelete.value = id;
  }

  function cancelDelete(): void {
    confirmDelete.value = null;
  }

  function confirmDeletion(): void {
    const id = confirmDelete.value;
    confirmDelete.value = null;
    if (id !== null) useServer().send({ DeleteSavedQuery: id });
  }

  return {
    list,
    dialog,
    confirmDelete,
    isDirty,
    openDialog,
    saveCurrent,
    cancelDialog,
    confirmSave,
    onQuerySaved,
    onSavedQueries,
    openSaved,
    requestDelete,
    cancelDelete,
    confirmDeletion,
  };
});
