// How sizes and ages read, as on the desktop (`ui-egui`'s `size_label` and `age`).

/** "1.2 MB", for progress and lists. */
export function sizeLabel(bytes: number): string {
  if (bytes < 1000) return `${bytes} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let value = bytes / 1000;
  let unit = 0;
  while (value >= 999.95 && unit + 1 < units.length) {
    value /= 1000;
    unit += 1;
  }
  return `${value.toFixed(1)} ${units[unit]}`;
}

export function age(seconds: number): string {
  if (seconds < 60) return "just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
  if (seconds < 86_400) return `${Math.floor(seconds / 3600)} h ago`;
  return `${Math.floor(seconds / 86_400)} days ago`;
}

/** A readable name for a storage adapter kind. */
export function kindLabel(kind: string): string {
  const names: Record<string, string> = { local: "Local folder", s3: "Amazon S3", smb: "SMB", nfs: "NFS" };
  return names[kind] ?? kind.toUpperCase();
}
