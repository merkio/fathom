/** Copies text; over plain HTTP the Clipboard API is missing, so the old way is used. */
export async function copyText(text: string): Promise<boolean> {
  try {
    // Absent outside secure contexts, whatever the types say.
    const clipboard = (navigator as { clipboard?: Clipboard }).clipboard;
    if (clipboard) {
      await clipboard.writeText(text);
      return true;
    }
  } catch {
    // Refused: try the other way.
  }
  const before = document.activeElement as HTMLElement | null;
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("aria-hidden", "true");
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.append(area);
  area.select();
  // eslint-disable-next-line @typescript-eslint/no-deprecated -- the only way over plain HTTP
  const copied = document.execCommand("copy");
  area.remove();
  before?.focus();
  return copied;
}
