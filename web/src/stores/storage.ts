// Storage connections (`presenter/export.rs`): the destinations exports, scripts and backups go
// to. Those of `fathom.toml` are read-only; S3 ones can be added here, and the form's fields
// are the server's.
import type { DestinationInfo, FormField, Result, StorageKindForm } from "@protocol";
import { defineStore } from "pinia";
import { ref, shallowRef } from "vue";
import { useExport } from "./export";
import { useServer } from "./server";

export type TestState =
  | { kind: "testing" }
  | { kind: "ok" }
  | { kind: "failed"; error: string };

/** The add/edit form. Typed secrets live here only until submitted. */
export interface StorageForm {
  /** The connection being edited (`null` for a new one). */
  original: string | null;
  name: string;
  kind: string;
  settings: Record<string, string>;
  secrets: Record<string, string>;
  /** Secrets already stored for the connection (the form shows "unchanged"). */
  storedSecrets: boolean;
  test: TestState | null;
  error: string | null;
  busy: boolean;
}

const tested = (result: Result<null, string>): TestState =>
  "Ok" in result ? { kind: "ok" } : { kind: "failed", error: result.Err };

export const useStorage = defineStore("storage", () => {
  const destinations = shallowRef<DestinationInfo[]>([]);
  /** Things wrong with the configuration, for the dialog. */
  const problems = ref<string[]>([]);
  /** The adapter kinds the server allows. */
  const kinds = ref<string[]>([]);
  const tests = ref(new Map<string, TestState>());
  /** The dialog, when open. */
  const dialog = ref<{ selected: string | null } | null>(null);
  const form = ref<StorageForm | null>(null);
  /** A storage connection the user asked to delete and has not confirmed yet. */
  const deleting = ref<string | null>(null);

  const find = (name: string | null) => destinations.value.find((d) => d.name === name);

  /** The kinds a user may add here, each with its form. */
  function addable(): StorageKindForm[] {
    const forms = useServer().welcome?.host.storage_kinds ?? [];
    return forms.filter((f) => kinds.value.includes(f.kind));
  }

  const fields = (kind: string): FormField[] =>
    useServer().welcome?.host.storage_kinds.find((k) => k.kind === kind)?.fields ?? [];

  function open(): void {
    dialog.value = { selected: destinations.value[0]?.name ?? null };
  }

  function close(): void {
    dialog.value = null;
    form.value = null;
    deleting.value = null;
  }

  /** Esc inside the dialog: leaves the form, if one is open. */
  function back(): boolean {
    if (!form.value) return false;
    cancelForm();
    return true;
  }

  function select(name: string): void {
    if (find(name)) {
      dialog.value = { selected: name };
      form.value = null;
    }
  }

  function newForm(kind: string): void {
    form.value = {
      original: null,
      name: "",
      kind,
      settings: {},
      secrets: {},
      storedSecrets: false,
      test: null,
      error: null,
      busy: false,
    };
  }

  function edit(name: string): void {
    const d = find(name);
    if (!d?.editable) return;
    form.value = {
      original: d.name,
      name: d.name,
      kind: d.kind,
      settings: { ...d.settings },
      secrets: {},
      storedSecrets: true,
      test: null,
      error: null,
      busy: false,
    };
  }

  function cancelForm(): void {
    form.value = null;
  }

  function draft(of: StorageForm) {
    const typed = Object.entries(of.secrets).filter(([, v]) => v);
    return {
      original_name: of.original,
      name: of.name,
      kind: of.kind,
      settings: { ...of.settings },
      secrets: Object.fromEntries(typed),
    };
  }

  function submit(): void {
    const f = form.value;
    if (!f || f.busy) return;
    f.error = null;
    f.busy = useServer().send({ SaveStorage: draft(f) });
  }

  function testForm(): void {
    const f = form.value;
    if (!f || f.test?.kind === "testing") return;
    if (useServer().send({ TestStorageDraft: draft(f) })) f.test = { kind: "testing" };
  }

  const deletable = (name: string) => !!find(name)?.editable;

  /** "Delete": asks first; nothing is deleted yet. */
  function requestDelete(name: string): void {
    if (deletable(name)) deleting.value = name;
  }

  function cancelDelete(): void {
    deleting.value = null;
  }

  /** The user confirmed the question. */
  function confirmDelete(): void {
    const name = deleting.value;
    deleting.value = null;
    if (name === null || !deletable(name) || !useServer().send({ DeleteStorage: name })) return;
    form.value = null;
    tests.value.delete(name);
    if (dialog.value) dialog.value = { selected: null };
  }

  function test(name: string): void {
    if (tests.value.get(name)?.kind === "testing" || !find(name)) return;
    if (useServer().send({ TestDestination: name })) tests.value.set(name, { kind: "testing" });
  }

  function onDestinations(items: DestinationInfo[], found: string[], allowed: string[]): void {
    destinations.value = items;
    problems.value = found;
    kinds.value = allowed;
    if (deleting.value !== null && !find(deleting.value)) deleting.value = null;
    if (dialog.value && !find(dialog.value.selected)) {
      dialog.value.selected = items[0]?.name ?? null;
    }
    useExport().onDestinations(items.map((d) => d.name));
  }

  function onSaved(result: Result<null, string>): void {
    const f = form.value;
    if (!f) return;
    f.busy = false;
    if ("Err" in result) {
      f.error = result.Err;
      return;
    }
    const name = f.name.trim();
    form.value = null;
    tests.value.delete(name);
    dialog.value = { selected: name };
  }

  /** An empty name: the form's values, not a saved connection. */
  function onTested(name: string, result: Result<null, string>): void {
    if (name) tests.value.set(name, tested(result));
    else if (form.value) form.value.test = tested(result);
  }

  /** The server is gone: nothing will answer a test or a save. */
  function connectionLost(): void {
    for (const [name, state] of tests.value) if (state.kind === "testing") tests.value.delete(name);
    if (form.value) {
      form.value.busy = false;
      if (form.value.test?.kind === "testing") form.value.test = null;
    }
  }

  return {
    destinations,
    problems,
    kinds,
    tests,
    dialog,
    form,
    deleting,
    find,
    addable,
    fields,
    open,
    close,
    select,
    newForm,
    edit,
    cancelForm,
    back,
    submit,
    testForm,
    requestDelete,
    cancelDelete,
    confirmDelete,
    test,
    onDestinations,
    onSaved,
    onTested,
    connectionLost,
  };
});
