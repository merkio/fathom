// State of the page that is neither saved on the server nor part of the presenter.
import { defineStore } from "pinia";
import { ref } from "vue";

export interface Sizes {
  explorer: number;
  side: number;
  results: number;
}

const KEY = "fathom.sizes";
const DEFAULTS: Sizes = { explorer: 260, side: 300, results: 340 };

/** Not there in tests. */
const storage = () => (globalThis as { localStorage?: Storage }).localStorage;

function stored(): Sizes {
  try {
    return { ...DEFAULTS, ...(JSON.parse(storage()?.getItem(KEY) ?? "{}") as Sizes) };
  } catch {
    return { ...DEFAULTS };
  }
}

export const useUi = defineStore("ui", () => {
  const sizes = ref<Sizes>(stored());
  /** The editor cursor last seen, per tab, for the status bar. */
  const cursors = ref(new Map<number, { line: number; column: number }>());

  /** A dialog that belongs to no other store. */
  const dialog = ref<"shortcuts" | "settings" | null>(null);

  /** Counts the "ask the AI" shortcut, so that the prompt takes the focus. */
  const askRequested = ref(0);

  function resize(panel: keyof Sizes, size: number): void {
    sizes.value[panel] = size;
    storage()?.setItem(KEY, JSON.stringify(sizes.value));
  }

  return { sizes, cursors, dialog, askRequested, resize };
});
