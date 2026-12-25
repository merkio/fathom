// The S3 server of the run, looked at through SeaweedFS's filer API: what Fathom stored, without
// trusting Fathom to say so.
import type { ConnectionDraft } from "../../../backends/protocol/typescript/protocol.ts";
import type { Api } from "./api.ts";

export const BUCKET = "fathom-e2e";
export const S3_KEY = "fathom-e2e-key";
export const S3_SECRET = "fathom-e2e-secret-key";

export function endpoint(): string {
  return `http://127.0.0.1:${process.env.FATHOM_E2E_S3_PORT}`;
}

const filer = (path: string) =>
  `http://127.0.0.1:${process.env.FATHOM_E2E_FILER_PORT}/buckets/${BUCKET}/${path
    .split("/")
    .map(encodeURIComponent)
    .join("/")}`;

/** A storage connection to a folder of the bucket that only this test uses. */
export function draft(name: string, prefix: string, secret = S3_SECRET): ConnectionDraft {
  return {
    original_name: null,
    name,
    kind: "s3",
    settings: { bucket: BUCKET, endpoint: endpoint(), region: "us-east-1", prefix: `${prefix}/` },
    secrets: { access_key_id: S3_KEY, secret_access_key: secret },
  };
}

export async function addStorage(api: Api, name: string, prefix: string): Promise<void> {
  api.send({ SaveStorage: draft(name, prefix) });
  const saved = await api.event<{ Ok?: null; Err?: string }>("StorageSaved");
  if (saved.Err !== undefined) throw new Error(saved.Err);
}

interface Entry {
  FullPath: string;
  Mode: number;
}

/** Go's bit for a directory in `os.FileMode`. */
const DIRECTORY = 0x80000000;

/** Every file under a folder of the bucket, as paths from the bucket. */
export async function files(folder: string): Promise<string[]> {
  const response = await fetch(`${filer(folder.replace(/\/$/, ""))}/?limit=1000`, {
    headers: { Accept: "application/json" },
  });
  if (response.status === 404) return [];
  const listing = (await response.json()) as { Entries: Entry[] | null };
  const found: string[] = [];
  for (const entry of listing.Entries ?? []) {
    const path = entry.FullPath.slice(`/buckets/${BUCKET}/`.length);
    if ((entry.Mode & DIRECTORY) !== 0) found.push(...(await files(path)));
    else found.push(path);
  }
  return found.sort();
}

export async function read(path: string): Promise<Buffer> {
  const response = await fetch(filer(path));
  if (!response.ok) throw new Error(`no ${path} in the bucket`);
  return Buffer.from(await response.arrayBuffer());
}

export async function write(path: string, content: Uint8Array): Promise<void> {
  const form = new FormData();
  form.set("file", new Blob([new Uint8Array(content)]), path.split("/").pop()!);
  const response = await fetch(filer(path), { method: "POST", body: form });
  if (!response.ok) throw new Error(`could not write ${path}: ${response.status}`);
}

/** Uploads that were started and neither finished nor aborted. */
export async function unfinishedUploads(): Promise<string[]> {
  return files(".uploads");
}
