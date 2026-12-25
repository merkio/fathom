// Keyboard shortcuts (`client-core`'s `keymap.rs`): the same actions with the same names, the
// browser's defaults, and what the server's `[keys]` replaces.
import type { KeyCombo } from "@protocol";
import { defineStore } from "pinia";
import { computed } from "vue";
import { isMac } from "@/lib/platform";
import { useServer } from "./server";

export const ACTIONS = [
  ["run_query", "Run query"],
  ["review_changes", "Review and apply row changes"],
  ["save_query", "Save query"],
  ["command_palette", "Command palette"],
  ["export_data", "Export results"],
  ["focus_mode", "Focus mode"],
  ["toggle_explorer", "Show or hide the explorer"],
  ["toggle_results", "Show or hide the results panel"],
  ["toggle_side_panel", "Show or hide the history and AI panel"],
  ["reset_layout", "Reset the layout"],
  ["ask_ai", "Ask the AI (focus the prompt)"],
  ["autocomplete", "Show autocomplete"],
  ["stage_deletion", "Mark the ticked rows for deletion"],
] as const;

export type Action = (typeof ACTIONS)[number][0];

const combo = (key: string, mods: Partial<KeyCombo> = {}): KeyCombo => ({
  command: false,
  alt: false,
  shift: false,
  ...mods,
  key,
});
const cmd = (key: string) => combo(key, { command: true });
const cmdShift = (key: string) => combo(key, { command: true, shift: true });
const altShift = (key: string) => combo(key, { alt: true, shift: true });

/**
 * The desktop's defaults, except where a browser uses the combination itself: Ctrl+1 and Ctrl+2
 * switch its tabs and Ctrl+H opens its history, so those are Alt+Shift here.
 */
export const DEFAULTS: Record<Action, KeyCombo[]> = {
  run_query: [cmd("Enter")],
  review_changes: [cmdShift("Enter")],
  save_query: [cmd("S")],
  command_palette: [cmd("K")],
  export_data: [cmdShift("E")],
  focus_mode: [cmdShift("F")],
  toggle_explorer: [altShift("1")],
  toggle_results: [altShift("2")],
  toggle_side_panel: [altShift("H")],
  reset_layout: [cmdShift("L")],
  ask_ai: [cmd("I")],
  autocomplete: [isMac ? combo("Space", { alt: true }) : cmd("Space")],
  stage_deletion: [combo("Delete"), combo("Backspace")],
};

/** Combinations a browser does not let a page have. */
export function reserved(k: KeyCombo): boolean {
  if (!k.command || k.alt) return false;
  return ["N", "T", "W", "Tab", "PageUp", "PageDown"].includes(k.key) || (k.key === "Q" && !k.shift);
}

const BY_CODE: Record<string, string> = {
  Space: "Space",
  Enter: "Enter",
  NumpadEnter: "Enter",
  Escape: "Escape",
  Tab: "Tab",
  Backspace: "Backspace",
  Delete: "Delete",
  Insert: "Insert",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  Comma: "Comma",
  Period: "Period",
  Minus: "Minus",
  Equal: "Equals",
  Slash: "Slash",
  Backslash: "Backslash",
  Semicolon: "Semicolon",
  BracketLeft: "OpenBracket",
  BracketRight: "CloseBracket",
  Backquote: "Backtick",
};

/** The pressed key by the names `[keys]` uses. */
export function keyName(event: Pick<KeyboardEvent, "key" | "code">): string | null {
  // A letter as the layout has it; digits and the rest by where they are, as Shift and Alt
  // change what they type.
  if (/^[a-z]$/i.test(event.key)) return event.key.toUpperCase();
  const letter = /^(?:Key|Digit|Numpad)([A-Z0-9])$/.exec(event.code);
  if (letter) return letter[1]!;
  if (/^F\d{1,2}$/.test(event.code)) return event.code;
  if (event.key === "+") return "Plus";
  return BY_CODE[event.code] ?? BY_CODE[event.key] ?? null;
}

export function matchesCombo(k: KeyCombo, event: KeyboardEvent, mac = isMac): boolean {
  const command = mac ? event.metaKey : event.ctrlKey;
  const other = mac ? event.ctrlKey : event.metaKey;
  return (
    !other && command === k.command && event.altKey === k.alt && event.shiftKey === k.shift && keyName(event) === k.key
  );
}

export function formatCombo(k: KeyCombo, mac = isMac): string {
  const parts = mac
    ? [k.shift && "Shift", k.alt && "Option", k.command && "Cmd"]
    : [k.command && "Ctrl", k.alt && "Alt", k.shift && "Shift"];
  return [...parts.filter(Boolean), k.key].join("+");
}

export const useKeys = defineStore("keys", () => {
  const overrides = computed(
    () => new Map(useServer().welcome?.keys.overrides.map((o) => [o.action, o.shortcuts]) ?? []),
  );
  const problems = computed(() => useServer().welcome?.keys.problems ?? []);

  const bindings = (action: Action): KeyCombo[] => overrides.value.get(action) ?? DEFAULTS[action];
  const changed = (action: Action) => overrides.value.has(action);
  const hint = (action: Action): string | null => {
    const first = bindings(action)[0];
    return first ? formatCombo(first) : null;
  };
  /** For `aria-keyshortcuts`. */
  const aria = (action: Action) =>
    bindings(action)
      .map((k) => formatCombo(k, false).replace("Ctrl", isMac ? "Meta" : "Control"))
      .join(" ") || undefined;
  const matches = (action: Action, event: KeyboardEvent) =>
    bindings(action).some((k) => matchesCombo(k, event));
  /** The action a key press stands for. */
  const actionOf = (event: KeyboardEvent): Action | null =>
    ACTIONS.find(([action]) => action !== "stage_deletion" && matches(action, event))?.[0] ?? null;

  return { problems, bindings, changed, hint, aria, matches, actionOf };
});
