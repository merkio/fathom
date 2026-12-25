// Storage connections against a real S3 server (SeaweedFS), and what a hosted server refuses.
import type { ConnectionDraft, ConnectionProfile } from "../../backends/protocol/typescript/protocol.ts";
import { login } from "./support/databases.ts";
import { App, command, dialog, expect, test } from "./support/fixtures.ts";
import { addStorage, BUCKET, draft, endpoint, files, S3_KEY, S3_SECRET } from "./support/s3.ts";

const declared = () => `
[[export.destination]]
name = "Declared archive"
kind = "s3"
bucket = "${BUCKET}"
endpoint = "${endpoint()}"
region = "us-east-1"
prefix = "declared/"
access_key_id = "${S3_KEY}"
secret_access_key = "${S3_SECRET}"

[[export.destination]]
name = "A folder"
kind = "local"
path = "/tmp/fathom-never"
`;

test.describe("storage connections", () => {
  test.use({ config: async ({}, use) => use(declared()) });

  test("are added with tested keys, edited and deleted; declared ones are read-only", async ({ page, server }) => {
    const app = new App(page);
    await app.goto(server);
    await command(page, "storage connections");
    const storage = dialog(page, "Storage connections");
    // What is wrong in the configuration is said, with the reason.
    await expect(storage).toContainText("A folder");
    await expect(storage).toContainText("does not use local folders");

    await storage.getByRole("button", { name: /^Declared archive/ }).click();
    await expect(storage).toContainText("fathom.toml (read-only)");
    await expect(storage.getByRole("button", { name: "Edit" })).toHaveCount(0);
    await expect(storage.getByRole("button", { name: "Delete" })).toHaveCount(0);
    await storage.getByRole("button", { name: "Test connection" }).click();
    await expect(storage.getByRole("status")).toContainText("Connected");

    // Only S3 may be added, and the form is the server's: no profile of the server's files.
    await expect(storage.getByRole("button", { name: /^\+ Add/ })).toHaveCount(1);
    await storage.getByRole("button", { name: /^\+ Add/ }).click();
    await expect(storage.getByLabel("AWS profile")).toHaveCount(0);
    await storage.getByLabel("Connection name").fill("My bucket");
    await storage.getByLabel("Bucket").fill(BUCKET);
    await storage.getByLabel("Endpoint URL").fill(endpoint());
    await storage.getByLabel("Region").fill("us-east-1");
    await storage.getByLabel("Default folder prefix").fill("mine/");
    await storage.getByLabel("Access key ID").fill(S3_KEY);
    await storage.getByLabel("Secret access key").fill("not-the-secret");
    await storage.getByRole("button", { name: "Test connection" }).click();
    await expect(storage.getByRole("alert")).toContainText(/denied|signature|403|not.*authori|InvalidAccessKey/i);
    await storage.getByLabel("Secret access key").fill(S3_SECRET);
    await storage.getByRole("button", { name: "Test connection" }).click();
    await expect(storage.getByRole("status").filter({ hasText: "probe" })).toBeVisible();
    await storage.getByRole("button", { name: "Save", exact: true }).click();
    await expect(storage.getByRole("heading", { name: "My bucket" })).toBeVisible();
    // The probe was removed again.
    expect(await files("mine")).toEqual([]);

    await storage.getByRole("button", { name: "Edit" }).click();
    await expect(storage.getByLabel("Secret access key")).toHaveValue("");
    await expect(storage.getByLabel("Secret access key")).toHaveAttribute("placeholder", /unchanged/);
    await storage.getByLabel("Default folder prefix").fill("moved/");
    await storage.getByRole("button", { name: "Save", exact: true }).click();
    await expect(storage).toContainText("moved/");
    await storage.getByRole("button", { name: "Test connection" }).click();
    await expect(storage.getByRole("status")).toContainText("Connected");

    // Asked first: keeping it keeps it.
    await storage.getByRole("button", { name: "Delete" }).click();
    const question = dialog(page, "Delete storage connection?");
    await expect(question).toContainText("`My bucket`");
    await question.getByRole("button", { name: "Keep it" }).click();
    await expect(question).toHaveCount(0);
    await expect(storage.getByRole("button", { name: /^My bucket/ })).toHaveCount(1);
    await storage.getByRole("button", { name: "Delete" }).click();
    await question.getByRole("button", { name: "Delete storage connection" }).click();
    await expect(storage.getByRole("button", { name: /^My bucket/ })).toHaveCount(0);
  });

  test("wrong keys are said for a saved connection too", async ({ page, server, api }) => {
    api.send({ SaveStorage: draft("Bad keys", "bad", "wrong") });
    await api.event("StorageSaved");
    const app = new App(page);
    await app.goto(server);
    await command(page, "storage connections");
    const storage = dialog(page, "Storage connections");
    await storage.getByRole("button", { name: /^Bad keys/ }).click();
    await storage.getByRole("button", { name: "Test connection" }).click();
    await expect(storage.getByRole("status")).toContainText("Failed");
    await expect(storage.getByRole("alert")).toBeVisible();
  });
});

test("a hosted server refuses what reaches its own files and credentials, also as raw messages", async ({
  api,
}) => {
  const s3 = draft("x", "refused");
  const refused: [ConnectionDraft, RegExp][] = [
    [{ ...s3, kind: "local", settings: { path: "/tmp" }, secrets: {} }, /local folders/],
    [{ ...s3, kind: "nfs", settings: { path: "/mnt" }, secrets: {} }, /declared in fathom\.toml/],
    [{ ...s3, kind: "smb", settings: { path: "/mnt" }, secrets: {} }, /declared in fathom\.toml/],
    [{ ...s3, settings: { ...s3.settings, profile: "default" } }, /profile/],
    // Without keys of its own the server's AWS credentials would be used.
    [{ ...s3, secrets: {} }, /access key/],
  ];
  for (const [what, why] of refused) {
    api.send({ TestStorageDraft: what });
    const tested = await api.event<{ result: { Err?: string } }>("DestinationTested");
    expect(tested.result.Err).toMatch(why);
    api.send({ SaveStorage: what });
    const saved = await api.event<{ Err?: string }>("StorageSaved");
    expect(saved.Err).toMatch(why);
  }

  const profile = (patch: Partial<ConnectionProfile>): ConnectionProfile => ({
    ...login("postgres", "no").profile,
    ...patch,
  });
  const connections: [ConnectionProfile, RegExp][] = [
    [profile({ driver_kind: "sqlite", database: "/etc/passwd" }), /sqlite/],
    [profile({ options: { sslrootcert: "/etc/passwd" } }), /sslrootcert/],
    [profile({ options: { sslkey: "/etc/passwd" } }), /sslkey/],
    [profile({ host: "/var/run/postgresql" }), /socket/],
  ];
  for (const [what, why] of connections) {
    api.send({ SaveConnection: { profile: what, password: "x" } });
    expect((await api.event<{ Err?: string }>("Saved")).Err).toMatch(why);
    api.send({ TestConnection: { profile: what, password: "x" } });
    expect((await api.event<{ Err?: string }>("TestFinished")).Err).toMatch(why);
  }
  // None of it was kept.
  await addStorage(api, "Fine", "fine");
  api.send("LoadDestinations");
  const listed = await api.event<{ items: { name: string }[] }>("Destinations");
  expect(listed.items.map((d) => d.name)).toEqual(["Fine"]);
});
