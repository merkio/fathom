// Where an export or a script goes inside a storage (`application::usecases::export_key`). The
// server checks again; this is for showing the name, and for saying early what is wrong with it.
import type { ExportFormat } from "@protocol";

export const EXTENSIONS: Record<ExportFormat, string> = {
  Csv: "csv",
  Json: "json",
  Sql: "sql",
  Parquet: "parquet",
};

const normalise = (s: string) => s.trim().replaceAll("\\", "/");

/** `folder/name.ext`, or `null` when the folder or name is refused. */
export function exportKey(folder: string, name: string, format: ExportFormat): string | null {
  const [dir, file] = [normalise(folder), normalise(name)];
  if (file.includes("/") || file === "." || file === ".." || dir.startsWith("/")) return null;
  if (dir.includes("\0") || file.includes("\0")) return null;
  const segments = dir.split("/").filter((s) => s && s !== ".");
  if (segments.includes("..")) return null;
  const stem = file || "fathom-export";
  const dot = stem.lastIndexOf(".");
  const named = dot > 0 && dot < stem.length - 1 ? stem : `${stem}.${EXTENSIONS[format]}`;
  return [...segments, named].join("/");
}

/** A file name for each table: `table.ext`, with the schema where two tables share a name. */
export function tableFiles(tables: { schema: string; table: string }[], format: ExportFormat): string[] {
  const clean = (s: string) => s.replace(/[/\\\0]/g, "_");
  const taken = new Set<string>();
  return tables.map((t) => {
    const shared = tables.some((o) => o.table === t.table && o.schema !== t.schema);
    const stem = shared ? `${clean(t.schema)}.${clean(t.table)}` : clean(t.table);
    const extension = EXTENSIONS[format];
    let file = `${stem}.${extension}`;
    for (let n = 2; taken.has(file.toLowerCase()); n++) file = `${stem}_${n}.${extension}`;
    taken.add(file.toLowerCase());
    return file;
  });
}
