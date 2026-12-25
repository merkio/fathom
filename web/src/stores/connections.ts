// The connection list and its editor (`presenter/connections.rs`).
import type { ConnectionProfile, DriverKind, Result } from "@protocol";
import { defineStore } from "pinia";
import { ref, shallowRef } from "vue";
import { formOf, isDeclared, newForm, toProfile, type ConnectionForm } from "./form";
import { useLayout } from "./layout";
import { useServer } from "./server";
import { useWorkspace } from "./workspace";

export const useConnections = defineStore("connections", () => {
  const list = shallowRef<ConnectionProfile[]>([]);
  /** What was wrong with the connections declared in `fathom.toml`. */
  const problems = ref<string[]>([]);
  const connecting = ref(new Set<string>());
  const form = ref<ConnectionForm | null>(null);
  const testing = ref(false);
  /** A connection the user asked to delete and has not confirmed yet. */
  const deleting = ref<string | null>(null);
  /** Set while a save started by "Connect & choose databases" is in flight. */
  const connectAfterSave = ref(false);
  /** Open the instances dialog once this connection is up. */
  const chooseAfterConnect = ref<string | null>(null);

  const find = (id: string) => list.value.find((c) => c.id === id);

  function newConnection(kinds: DriverKind[] = useServer().driverKinds): void {
    form.value = newForm(kinds[0]);
  }

  function edit(id: string): void {
    const profile = find(id);
    if (profile && !isDeclared(profile)) form.value = formOf(profile);
  }

  function cancelForm(): void {
    form.value = null;
  }

  /** Whether the form was valid and sent. */
  function saveForm(): boolean {
    const server = useServer();
    if (!form.value) return false;
    const profile = toProfile(form.value);
    if ("error" in profile) {
      server.error(profile.error);
      return false;
    }
    const password = form.value.password || null;
    form.value.password = "";
    return server.send({ SaveConnection: { profile, password } });
  }

  /** "Connect & choose databases". */
  function saveFormAndChoose(): void {
    connectAfterSave.value = true;
    // An invalid form sends nothing; do not leave the flag armed for a later save.
    if (!saveForm()) connectAfterSave.value = false;
  }

  function testForm(): void {
    const server = useServer();
    if (!form.value) return;
    const profile = toProfile(form.value);
    if ("error" in profile) {
      server.error(profile.error);
      return;
    }
    // Testing keeps the typed password in the form so it can still be saved.
    const password = form.value.password || null;
    testing.value = server.send({ TestConnection: { profile, password } });
  }

  const deletable = (id: string) => {
    const profile = find(id);
    return !!profile && !isDeclared(profile);
  };

  /** "Delete": asks first; nothing is deleted yet. */
  function requestDelete(id: string): void {
    if (deletable(id)) deleting.value = id;
  }

  function cancelDelete(): void {
    deleting.value = null;
  }

  function confirmDelete(): void {
    const id = deleting.value;
    deleting.value = null;
    if (id !== null && deletable(id)) useServer().send({ DeleteConnection: id });
  }

  function connect(id: string): void {
    if (!connecting.value.has(id) && useServer().send({ Connect: id })) connecting.value.add(id);
  }

  function onSaved(result: Result<ConnectionProfile, string>): void {
    const server = useServer();
    if ("Err" in result) {
      connectAfterSave.value = false;
      server.error(`Could not save: ${result.Err}`);
      return;
    }
    form.value = null;
    server.info(`Saved \`${result.Ok.name}\``);
    server.send("LoadConnections");
    if (connectAfterSave.value) {
      connectAfterSave.value = false;
      chooseAfterConnect.value = result.Ok.id;
      connect(result.Ok.id);
    }
  }

  function onConnections(result: Result<ConnectionProfile[], string>): void {
    if ("Err" in result) {
      useServer().error(`Could not load connections: ${result.Err}`);
      return;
    }
    list.value = result.Ok;
    useWorkspace().dropForgottenTabs(result.Ok);
  }

  function onConnected(connection: string, result: Result<number, string>): void {
    connecting.value.delete(connection);
    if ("Err" in result) {
      useServer().error(result.Err);
      return;
    }
    useWorkspace().onConnected(connection, result.Ok);
    if (chooseAfterConnect.value === connection) {
      chooseAfterConnect.value = null;
      useLayout().openInstances(connection);
    }
  }

  function onProblems(found: string[]): void {
    if (JSON.stringify(found) !== JSON.stringify(problems.value)) useServer().error(found.join("\n"));
    problems.value = found;
  }

  return {
    list,
    problems,
    connecting,
    form,
    testing,
    connectAfterSave,
    chooseAfterConnect,
    find,
    newConnection,
    edit,
    cancelForm,
    saveForm,
    saveFormAndChoose,
    testForm,
    deleting,
    requestDelete,
    cancelDelete,
    confirmDelete,
    connect,
    onSaved,
    onConnections,
    onConnected,
    onProblems,
  };
});
