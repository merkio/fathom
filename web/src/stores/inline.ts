// LLM inline suggestions (`client-core`'s `inline.rs` and `presenter/inline.rs`). Off by
// default. After the user stops typing for a moment a request is sent; any further keystroke
// makes it stale, cancels it and hides the suggestion. Nothing is sent while they are off (the
// server refuses too).
import type { InlineCompletion, InlineSettings, Result, StatementKind } from "@protocol";
import { defineStore } from "pinia";
import { ref, shallowRef } from "vue";
import { useAi } from "./ai";
import { useCompletion } from "./completion";
import { useConnections } from "./connections";
import { useServer } from "./server";
import { newCompletion } from "./types";
import { useWorkspace } from "./workspace";

/** Quiet time after the last keystroke before a request is sent. */
export const DEBOUNCE_MS = 400;

/** Where the user is. Two equal snapshots mean "nothing changed". */
export interface Snapshot {
  tab: number;
  cursor: number;
  text: string;
}

export interface Ghost {
  text: string;
  safety: StatementKind | null;
  at: Snapshot;
}

export interface Tick {
  cancel: number | null;
  request: number | null;
  wakeIn: number | null;
}

const equal = (a: Snapshot | null, b: Snapshot) =>
  a !== null && a.tab === b.tab && a.cursor === b.cursor && a.text === b.text;

/** The cursor sits where a suggestion cannot overlap existing text. */
export function eligible(text: string, cursor: number): boolean {
  return !!text.slice(0, cursor).trim() && !text.slice(cursor).split("\n")[0]!.trim();
}

export const useInline = defineStore("inline", () => {
  const settings = ref<InlineSettings>({ enabled: false, provider: null, model: null });
  /** The last failure, shown in the settings (never as a popup). */
  const error = ref<string | null>(null);
  const ghost = shallowRef<Ghost | null>(null);
  let pending: { at: Snapshot; since: number } | null = null;
  let inFlight: { id: number; at: Snapshot } | null = null;
  let requested: Snapshot | null = null;
  let nextId = 1;

  /** Forgets everything; returns the request to cancel, if one is running. */
  function reset(): number | null {
    const running = inFlight?.id ?? null;
    ghost.value = null;
    pending = null;
    requested = null;
    inFlight = null;
    return running;
  }

  /** Drives the debounce. With `enabled` false everything is cleared and cancelled. */
  function step(now: number, enabled: boolean, snapshot: Snapshot, fits: boolean): Tick {
    const tick: Tick = { cancel: null, request: null, wakeIn: null };
    if (!enabled || !fits) {
      tick.cancel = reset();
      return tick;
    }
    if (!pending || !equal(pending.at, snapshot)) {
      // Something changed: whatever was suggested or running is stale.
      tick.cancel = inFlight?.id ?? null;
      inFlight = null;
      ghost.value = null;
      requested = null;
      pending = { at: snapshot, since: now };
      tick.wakeIn = DEBOUNCE_MS;
      return tick;
    }
    if (equal(requested, snapshot)) return tick;
    const waited = Math.max(0, now - pending.since);
    if (waited < DEBOUNCE_MS) {
      tick.wakeIn = DEBOUNCE_MS - waited;
      return tick;
    }
    const id = nextId++;
    requested = snapshot;
    inFlight = { id, at: snapshot };
    tick.request = id;
    return tick;
  }

  /** The connection's own override if it has one, else the global switch, and only with a
   * provider and model chosen. */
  function enabledFor(connection: string): boolean {
    const override = useConnections().find(connection)?.options.inline_ai;
    const on = override === "on" ? true : override === "off" ? false : settings.value.enabled;
    return on && settings.value.provider !== null && settings.value.model !== null;
  }

  function cancel(id: number | null): void {
    if (id !== null) useServer().send({ InlineCancel: id });
  }

  /** Drives the debounce for the editor. Returns when to check again. */
  function tick(now: number, tab: number, cursor: number, focused: boolean, popupOpen: boolean): number | null {
    const t = useWorkspace().tab(tab);
    if (!t || t.session === null) {
      cancel(reset());
      return null;
    }
    // A completion popup has priority, and so does filling in a snippet.
    const enabled =
      focused && !popupOpen && !useCompletion().placeholder(tab) && enabledFor(t.connection);
    const next = step(now, enabled, { tab, cursor, text: t.text }, eligible(t.text, cursor));
    cancel(next.cancel);
    if (next.request !== null) {
      // The server counts the cursor in bytes.
      const bytes = new TextEncoder().encode(t.text.slice(0, cursor)).length;
      useServer().send({
        InlineSuggest: { id: next.request, session: t.session, text: t.text, cursor: bytes },
      });
    }
    return next.wakeIn;
  }

  /** The suggestion, if it was made for exactly this tab, cursor and text. */
  function ghostFor(tab: number, cursor: number): Ghost | null {
    const t = useWorkspace().tab(tab);
    const found = ghost.value;
    return t && found && equal(found.at, { tab, cursor, text: t.text }) ? found : null;
  }

  /** Tab: inserts the suggestion at the cursor and returns the new cursor. It is not run. */
  function accept(tab: number, cursor: number): number | null {
    const found = ghostFor(tab, cursor);
    const t = useWorkspace().tab(tab);
    if (!found || !t) return null;
    ghost.value = null;
    pending = null;
    requested = null;
    t.text = t.text.slice(0, cursor) + found.text + t.text.slice(cursor);
    t.completion = newCompletion();
    return cursor + found.text.length;
  }

  /** Esc: hides the suggestion until the text or cursor changes. */
  function hide(): void {
    ghost.value = null;
  }

  function onText(id: number, completion: InlineCompletion): void {
    if (inFlight?.id !== id) return;
    ghost.value = { text: completion.suggestion.text, safety: completion.safety, at: inFlight.at };
    error.value = null;
  }

  function onDone(id: number, failed: string | null): void {
    if (inFlight?.id !== id) return;
    inFlight = null;
    if (failed !== null) error.value = failed;
  }

  function save(): void {
    useServer().send({ SaveInlineSettings: { ...settings.value } });
  }

  /** The master switch. Turning it off also cancels what is running. */
  function setEnabled(enabled: boolean): void {
    settings.value = { ...settings.value, enabled };
    if (!enabled) cancel(reset());
    save();
  }

  function selectProvider(id: string): void {
    if (settings.value.provider === id) return;
    settings.value = { ...settings.value, provider: id, model: null };
    useAi().listModels(id);
    save();
  }

  function selectModel(model: string): void {
    settings.value = { ...settings.value, model };
    save();
  }

  function onSettings(result: Result<InlineSettings, string>): void {
    if ("Err" in result) {
      useServer().error(`Could not load inline settings: ${result.Err}`);
      return;
    }
    if (result.Ok.provider !== null) useAi().listModels(result.Ok.provider);
    settings.value = { ...result.Ok };
  }

  function connectionLost(): void {
    reset();
  }

  return {
    settings,
    error,
    ghost,
    reset,
    step,
    enabledFor,
    tick,
    ghostFor,
    accept,
    hide,
    onText,
    onDone,
    setEnabled,
    selectProvider,
    selectModel,
    onSettings,
    connectionLost,
  };
});
