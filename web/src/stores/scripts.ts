// `.sql` scripts on a storage (`presenter/scripts.rs`): saving the editor's text, browsing,
// opening in a new tab and deleting. Opening never runs anything, and deleting asks first.
import type { Listing, Result, StoredFile } from "@protocol";
import { defineStore } from "pinia";
import { ref } from "vue";
import { useExport } from "./export";
import { useServer } from "./server";
import { useStorage } from "./storage";
import type { Load } from "./types";
import { unixLines, useWorkspace } from "./workspace";

export type ScriptMode = "save" | "open";

export interface ScriptsDialog {
  mode: ScriptMode;
  destination: string | null;
  folder: string;
  name: string;
  /** Saving: the tab whose text is saved. */
  tab: number | null;
  files: Load<Listing>;
  filter: string;
  /** A save or an open is under way. */
  busy: boolean;
  /** The file being opened. */
  opening: string | null;
  confirmDelete: string | null;
  error: string | null;
}

export const useScripts = defineStore("scripts", () => {
  const dialog = ref<ScriptsDialog | null>(null);

  const newDialog = (mode: ScriptMode): ScriptsDialog => {
    const destinations = useStorage().destinations;
    // The one used last for exports, else the first.
    const last = destinations.find((d) => d.name === useExport().destination);
    return {
      mode,
      destination: (last ?? destinations[0])?.name ?? null,
      folder: "",
      name: "",
      tab: null,
      files: { kind: "loading" },
      filter: "",
      busy: false,
      opening: null,
      confirmDelete: null,
      error: null,
    };
  };

  function openSave(): void {
    const t = useWorkspace().selectedTab();
    if (!t?.text.trim()) {
      useServer().error("There is no SQL to save.");
      return;
    }
    // A named query keeps its name; "main #1" is not a file name anyone wants.
    const name = t.saved !== null || t.title.endsWith(".sql") ? t.title.replace(/[/\\]/g, "_") : "";
    dialog.value = { ...newDialog("save"), tab: t.id, name };
  }

  function openBrowser(): void {
    dialog.value = newDialog("open");
    refresh();
  }

  function close(): void {
    dialog.value = null;
  }

  function choose(name: string): void {
    const d = dialog.value;
    if (!d || d.destination === name || !useStorage().find(name)) return;
    d.destination = name;
    d.error = null;
    d.confirmDelete = null;
    d.opening = null;
    d.busy = false;
    if (d.mode === "open") refresh();
  }

  /** Lists the chosen destination again. */
  function refresh(): void {
    const d = dialog.value;
    if (!d) return;
    if (d.destination === null) {
      d.files = { kind: "failed", error: "No storage is configured." };
      return;
    }
    d.files = { kind: "loading" };
    useServer().send({ ListScripts: d.destination });
  }

  /** The listed files that match the filter. */
  function files(): StoredFile[] {
    const d = dialog.value;
    if (!d || d.files.kind !== "ready") return [];
    const filter = d.filter.trim().toLowerCase();
    return d.files.value.files.filter((f) => !filter || f.path.toLowerCase().includes(filter));
  }

  /** Sends the editor's text as it is now. */
  function save(): void {
    const d = dialog.value;
    if (!d || d.mode !== "save" || d.busy) return;
    const text = d.tab === null ? undefined : useWorkspace().tab(d.tab)?.text;
    if (d.destination === null) d.error = "Choose a destination.";
    else if (text === undefined) d.error = "The tab was closed.";
    else {
      d.error = null;
      d.busy = useServer().send({
        SaveScript: { destination: d.destination, folder: d.folder, name: d.name, text },
      });
    }
  }

  function open(path: string): void {
    const d = dialog.value;
    if (!useWorkspace().open.length) {
      useServer().error("Connect to a database first, then open the script.");
      return;
    }
    if (!d || d.busy || d.destination === null) return;
    d.error = null;
    if (useServer().send({ OpenScript: { destination: d.destination, path } })) {
      d.busy = true;
      d.opening = path;
    }
  }

  function requestDelete(path: string): void {
    if (dialog.value) dialog.value.confirmDelete = path;
  }

  function cancelDelete(): void {
    if (dialog.value) dialog.value.confirmDelete = null;
  }

  /** Esc inside the dialog: takes back the question, if one is asked. */
  function back(): boolean {
    if (!dialog.value?.confirmDelete) return false;
    cancelDelete();
    return true;
  }

  function confirmDeletion(): void {
    const d = dialog.value;
    if (!d) return;
    const path = d.confirmDelete;
    d.confirmDelete = null;
    if (path !== null && d.destination !== null) {
      useServer().send({ DeleteScript: { destination: d.destination, path } });
    }
  }

  function onSaved(result: Result<string, string>): void {
    if ("Ok" in result) {
      if (dialog.value?.mode === "save") dialog.value = null;
      useServer().info(`Saved the script to ${result.Ok}`);
      return;
    }
    if (dialog.value) {
      dialog.value.busy = false;
      dialog.value.error = result.Err;
    }
    useServer().error(`Could not save: ${result.Err}`);
  }

  function onScripts(destination: string, result: Result<Listing, string>): void {
    const d = dialog.value;
    if (d?.destination !== destination) return;
    d.files = "Ok" in result ? { kind: "ready", value: result.Ok } : { kind: "failed", error: result.Err };
  }

  function onOpened(destination: string, path: string, result: Result<string, string>): void {
    const d = dialog.value;
    // Only what the dialog is still waiting for.
    if (d?.destination !== destination || d.opening !== path) return;
    d.busy = false;
    d.opening = null;
    if ("Err" in result) {
      d.error = result.Err;
      return;
    }
    const workspace = useWorkspace();
    const session = workspace.selectedTab()?.session ?? workspace.open[0]?.session ?? null;
    const t = session === null ? undefined : workspace.tab(workspace.newTab(session));
    if (!t) {
      useServer().error("Connect to a database first, then open the script.");
      return;
    }
    t.title = path.split("/").pop()!;
    t.text = unixLines(result.Ok);
    dialog.value = null;
    useServer().info(`Opened \`${path}\`; it was not run.`);
  }

  function onDeleted(destination: string, path: string, result: Result<null, string>): void {
    if ("Err" in result) {
      useServer().error(`Could not delete: ${result.Err}`);
      return;
    }
    const d = dialog.value;
    if (d?.destination === destination && d.files.kind === "ready") {
      const left = d.files.value.files.filter((f) => f.path !== path);
      d.files = { kind: "ready", value: { ...d.files.value, files: left } };
    }
    useServer().info(`Deleted \`${path}\``);
  }

  function connectionLost(): void {
    const d = dialog.value;
    if (!d) return;
    d.busy = false;
    d.opening = null;
    if (d.files.kind === "loading") {
      d.files = { kind: "failed", error: "The connection to the server was lost." };
    }
  }

  return {
    dialog,
    openSave,
    openBrowser,
    close,
    choose,
    refresh,
    files,
    save,
    open,
    requestDelete,
    cancelDelete,
    back,
    confirmDeletion,
    onSaved,
    onScripts,
    onOpened,
    onDeleted,
    connectionLost,
  };
});
