// The editor's rules (`presenter/completion.rs`): when the popup shows, what accepting does,
// snippet placeholders, signature help and diagnostics. All offline; offsets are JavaScript's.
import type { CompletionRequest, Diagnostic, SignatureHelp, Suggestion } from "@protocol";
import { defineStore } from "pinia";
import { engineOf } from "./engines";
import { useLayout } from "./layout";
import { useServer } from "./server";
import { newCompletion, sameAnchor, type Anchor, type Asked, type Snippet, type Tab } from "./types";
import { useWorkspace } from "./workspace";
import type { Engine } from "@/sql/engine";

/** Shown with the popup while tables and columns are missing from it. */
export const SCHEMA_LOADING = "Loading the schema...";

export const shownText = (s: Suggestion) => s.label ?? s.text;

/** Follows an edit of a snippet's text. `false`: it was not made inside the current stop. */
function follow(snippet: Snippet, text: string): boolean {
  if (text === snippet.text) return true;
  const stop = { ...snippet.stops[snippet.current]! };
  const after = snippet.text.length - stop.end;
  const inside =
    text.length >= stop.start + after &&
    text.slice(0, stop.start) === snippet.text.slice(0, stop.start) &&
    text.endsWith(snippet.text.slice(stop.end));
  if (!inside) return false;
  const end = text.length - after;
  snippet.stops[snippet.current]!.end = end;
  snippet.typed = true;
  // Stops further on in the text move with it, whatever their place in the Tab order.
  snippet.stops.forEach((other, i) => {
    if (i !== snippet.current && other.start >= stop.end) {
      other.start += end - stop.end;
      other.end += end - stop.end;
    }
  });
  snippet.text = text;
  return true;
}

const sameAsked = (a: Asked, b: Asked) =>
  a.text === b.text && a.cursor === b.cursor && a.generation === b.generation;

export const useCompletion = defineStore("completion", () => {
  const workspace = () => useWorkspace();
  const tab = (id: number): Tab | undefined => workspace().tab(id);
  const anchorOf = (t: Tab, cursor: number): Anchor => [cursor, t.text.length];

  /** The engine of the tab's session and the request for `cursor` in its text. */
  function request(id: number, cursor: number): [Engine, CompletionRequest] | null {
    const t = tab(id);
    const o = t && workspace().openOf(t.session);
    const engine = engineOf(t?.session ?? null);
    if (!t || !o || !engine) return null;
    return [
      engine,
      {
        sql: t.text,
        cursor,
        options: {
          table_aliases: useLayout().prefs.table_aliases,
          snippets: true,
          database: o.dialect.databases === "Shared" ? o.database : null,
          known_tables: [...o.temporaryTables],
        },
      },
    ];
  }

  const asked = (t: Tab, cursor: number): Asked => ({
    text: t.text,
    cursor,
    generation: useServer().generation,
  });

  function suggestions(id: number, cursor: number): Suggestion[] {
    const prepared = request(id, cursor);
    return prepared ? prepared[0].complete(prepared[1]).suggestions : [];
  }

  /**
   * The suggestions the popup should show now (possibly none): only while typing a name (or
   * after `.`, or when requested), not after Esc, not right after a completed word, and `*` is
   * only expanded on request.
   */
  function popup(id: number, cursor: number): Suggestion[] {
    const t = tab(id);
    if (!t) return [];
    const key = asked(t, cursor);
    const cached = t.completion.suggestions;
    const all = cached && sameAsked(cached.asked, key) ? cached.list : suggestions(id, cursor);
    const state = t.completion;
    state.suggestions = { asked: key, list: all };
    const anchor = anchorOf(t, cursor);
    if (!sameAnchor(state.selectedFor, anchor)) {
      state.selected = 0;
      state.selectedFor = anchor;
    }
    const requested = sameAnchor(state.requested, anchor);
    const list = requested ? all : all.filter((s) => s.kind !== "Expand");
    const first = list[0];
    if (!first) return [];
    let typing = first.range.start < first.range.end || t.text.slice(0, cursor).endsWith(".");
    const completed = list.some((s) => {
      if (!s.exact || s.kind === "Snippet") return false;
      const typed = t.text.slice(s.range.start, cursor);
      const rest = s.text.slice(typed.length);
      return (
        s.text.length >= typed.length &&
        s.text.slice(0, typed.length).toLowerCase() === typed.toLowerCase() &&
        (rest === "" || rest.startsWith(" ") || rest.startsWith("("))
      );
    });
    const untouched = !!state.snippet && !state.snippet.typed && state.snippet.text === t.text;
    typing = typing && !completed && !untouched;
    if (sameAnchor(state.dismissed, anchor) || !(requested || typing)) return [];
    state.selected = Math.min(state.selected, list.length - 1);
    return list;
  }

  /** A note to show with the popup, or in its place, while the schema loads. */
  function popupHint(id: number, cursor: number): string | null {
    const t = tab(id);
    const o = t && workspace().openOf(t.session);
    if (!t || !o) return null;
    const anchor = anchorOf(t, cursor);
    const naming = /[\p{Alphabetic}\p{N}_.]$/u.test(t.text.slice(0, cursor));
    const wanted = sameAnchor(t.completion.requested, anchor) || naming;
    return o.schema.kind === "loading" && wanted && !sameAnchor(t.completion.dismissed, anchor)
      ? SCHEMA_LOADING
      : null;
  }

  /** Enter accepts only after the user asked: moved the highlight or requested the popup. */
  function enterAccepts(id: number, cursor: number): boolean {
    const t = tab(id);
    if (!t) return false;
    const anchor = anchorOf(t, cursor);
    return sameAnchor(t.completion.requested, anchor) || sameAnchor(t.completion.navigated, anchor);
  }

  function moveSelection(id: number, delta: number, length: number): void {
    const state = tab(id)?.completion;
    if (!state || length === 0) return;
    const current = Math.min(state.selected, length - 1);
    state.selected = (((current + delta) % length) + length) % length;
    state.navigated = state.selectedFor;
  }

  function dismiss(id: number, cursor: number): void {
    const t = tab(id);
    if (t) t.completion.dismissed = anchorOf(t, cursor);
  }

  /** Ctrl+Space: show the popup even though nothing has been typed yet. */
  function requestPopup(id: number, cursor: number): void {
    const t = tab(id);
    if (!t) return;
    t.completion.dismissed = null;
    t.completion.requested = anchorOf(t, cursor);
  }

  /** Applies a suggestion to the tab's text and returns the new cursor. */
  function accept(id: number, suggestion: Suggestion): number | null {
    const t = tab(id);
    if (!t) return null;
    const { start, end: to } = suggestion.range;
    const splits = (at: number) => /[\ud800-\udbff][\udc00-\udfff]/.test(t.text.slice(at - 1, at + 1));
    if (start < 0 || start > to || to > t.text.length || splits(start) || splits(to)) return null;
    t.text = t.text.slice(0, start) + suggestion.text + t.text.slice(to);
    const outer = t.completion.snippet;
    t.completion = newCompletion();
    const end = start + suggestion.text.length;
    if (!suggestion.placeholders.length) {
      // Accepted while filling in a placeholder.
      t.completion.snippet = outer && follow(outer, t.text) ? outer : null;
      // The accepted word is complete: no popup for it (after `schema.` there is more).
      if (!suggestion.text.endsWith(".")) t.completion.dismissed = [end, t.text.length];
      return end;
    }
    const stops = suggestion.placeholders.map((p) => ({ start: start + p.start, end: start + p.end }));
    stops.push({ start: end, end });
    const cursor = stops[0]!.end;
    t.completion.snippet = { stops, current: 0, text: t.text, typed: false };
    return cursor;
  }

  /** The text to have selected while a snippet is being filled in. */
  function placeholder(id: number): { start: number; end: number } | null {
    const snippet = tab(id)?.completion.snippet;
    const stop = snippet?.stops[snippet.current];
    return stop ? { ...stop } : null;
  }

  /** Every placeholder still to be visited, for drawing. */
  function placeholders(id: number): { start: number; end: number }[] {
    const snippet = tab(id)?.completion.snippet;
    return snippet ? snippet.stops.slice(snippet.current, -1).map((s) => ({ ...s })) : [];
  }

  /** Tab (or Shift+Tab) inside a snippet: the range to select next. */
  function nextPlaceholder(id: number, backwards: boolean): { start: number; end: number } | null {
    const t = tab(id);
    const snippet = t?.completion.snippet;
    if (!t || !snippet) return null;
    if (!follow(snippet, t.text)) {
      t.completion.snippet = null;
      return null;
    }
    snippet.current = backwards ? Math.max(0, snippet.current - 1) : snippet.current + 1;
    snippet.typed = false;
    const stop = snippet.stops[snippet.current];
    // The last stop only leaves the snippet.
    if (snippet.current + 1 >= snippet.stops.length) t.completion.snippet = null;
    return stop ? { ...stop } : null;
  }

  /** Keeps the placeholders in step with typing; leaving them ends the snippet. */
  function syncPlaceholders(id: number, cursor: number): void {
    const t = tab(id);
    const snippet = t?.completion.snippet;
    if (!t || !snippet) return;
    let kept = follow(snippet, t.text);
    if (kept) {
      const stop = snippet.stops[snippet.current]!;
      kept = stop.start <= cursor && cursor <= stop.end;
    }
    if (!kept) t.completion.snippet = null;
  }

  function cancelPlaceholders(id: number): void {
    const t = tab(id);
    if (t) t.completion.snippet = null;
  }

  function signatureHelp(id: number, cursor: number): SignatureHelp | null {
    const t = tab(id);
    if (!t || sameAnchor(t.completion.dismissed, anchorOf(t, cursor))) return null;
    const prepared = request(id, cursor);
    return prepared ? prepared[0].signatureHelp(prepared[1]) : null;
  }

  /** Unknown and ambiguous names; none while switched off or the schema is not current. */
  function diagnostics(id: number, cursor: number): Diagnostic[] {
    const t = tab(id);
    const ready = workspace().openOf(t?.session ?? null)?.schema.kind === "ready";
    if (!t || !ready || !useLayout().prefs.diagnostics) return [];
    const key = asked(t, cursor);
    const cached = t.completion.diagnostics;
    if (cached && sameAsked(cached.asked, key)) return cached.list;
    const prepared = request(id, cursor);
    const list = prepared ? prepared[0].diagnose(prepared[1]) : [];
    t.completion.diagnostics = { asked: key, list };
    return list;
  }

  return {
    suggestions,
    popup,
    popupHint,
    enterAccepts,
    moveSelection,
    dismiss,
    requestPopup,
    accept,
    placeholder,
    placeholders,
    nextPlaceholder,
    syncPlaceholders,
    cancelPlaceholders,
    signatureHelp,
    diagnostics,
  };
});
