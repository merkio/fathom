// The platform's command key, for the few shortcuts of this part (the configurable keymap of
// the desktop app comes with the settings).
export const isMac = /Macintosh|iPhone|iPad/.test((globalThis as { navigator?: Navigator }).navigator?.userAgent ?? "");
export const commandKey = isMac ? "⌘" : "Ctrl";
export const hasCommand = (e: KeyboardEvent) => (isMac ? e.metaKey : e.ctrlKey);
