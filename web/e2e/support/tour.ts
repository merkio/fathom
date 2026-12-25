// A walk through the screens of exports, storage, backups and the AI, with something to show on
// each: used by the accessibility checks and for the screenshots.
import type { Page } from "@playwright/test";
import type { Api } from "./api.ts";
import { unique } from "./api.ts";
import { login } from "./databases.ts";
import { App, command, connected, dialog, expect } from "./fixtures.ts";
import type { FakeLlm } from "./llm.ts";
import { addStorage } from "./s3.ts";
import type { Server } from "./server.ts";

export async function tour(
  page: Page,
  server: Server,
  api: Api,
  llm: FakeLlm,
  visit: (name: string) => Promise<void>,
): Promise<void> {
  await addStorage(api, "Analytics archive", unique("tour"));
  const app: App = await connected(page, server, api, login("postgres", "Analytics"));
  await app.schemaReady("customers");
  const close = async () => {
    await page.keyboard.press("Escape");
    await expect(page.locator("dialog[open]")).toHaveCount(0);
  };

  await command(page, "storage connections");
  const storage = dialog(page, "Storage connections");
  await storage.getByRole("button", { name: /^Analytics archive/ }).click();
  await storage.getByRole("button", { name: "Test connection" }).click();
  await expect(storage.getByRole("status")).toContainText("Connected");
  await visit("storage");
  await storage.getByRole("button", { name: /^\+ Add/ }).click();
  await visit("storage-form");
  await storage.getByRole("button", { name: "Cancel" }).click();
  // Asked first; "Keep it" leaves the connection for what follows.
  await storage.getByRole("button", { name: /^Analytics archive/ }).click();
  await storage.getByRole("button", { name: "Delete", exact: true }).click();
  await visit("delete-storage");
  await dialog(page, "Delete storage connection?").getByRole("button", { name: "Keep it" }).click();
  await close();

  await app.run("SELECT * FROM customers ORDER BY id");
  await expect(app.cell("Olivia")).toBeVisible();
  await app.results.getByRole("button", { name: "Export..." }).click();
  await visit("export");
  await dialog(page, "Export results").getByLabel("File name").fill("customers");
  await dialog(page, "Export results").getByRole("button", { name: "Export", exact: true }).click();
  await expect(app.status).toContainText("Exported 3 row(s)");
  await app.node("customers").locator(".label").click({ modifiers: ["ControlOrMeta"] });
  await app.node("orders").locator(".label").click({ modifiers: ["ControlOrMeta"] });
  await visit("picked-tables");
  await app.node("orders").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Export 2 tables..." }).click();
  await visit("export-tables");
  await close();

  await page.getByRole("button", { name: "Save to storage" }).click();
  await dialog(page, "Save to storage").getByLabel("File name").fill("report");
  await visit("script-save");
  await dialog(page, "Save to storage").getByRole("button", { name: "Save", exact: true }).click();
  await expect(app.status).toContainText("Saved the script");
  await page.getByRole("button", { name: "Open from storage" }).click();
  await expect(page.getByRole("button", { name: "report.sql", exact: true })).toBeVisible();
  await visit("script-open");
  await close();

  await app.instance("Analytics").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Back up..." }).click();
  const backup = dialog(page, "Back up databases");
  await expect(backup.getByRole("group", { name: "Contents" })).toBeVisible();
  await expect(backup).not.toContainText("Asking the server");
  await backup.getByRole("checkbox", { name: "Only chosen tables" }).check();
  await visit("backup");
  await backup.getByRole("checkbox", { name: "Only chosen tables" }).uncheck();
  await backup.getByRole("button", { name: "Back up", exact: true }).click();
  await expect(dialog(page, "Jobs")).toContainText("Backed up:", { timeout: 60_000 });
  await visit("jobs");
  await close();
  await app.instance("Analytics").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Restore a backup..." }).click();
  const restore = dialog(page, "Restore a backup");
  await restore.getByRole("radio", { name: /\bshop\b/ }).check();
  await visit("restore");
  await restore.getByRole("radio", { name: "An existing database" }).check();
  await restore.getByLabel("Database name").fill("shop");
  await restore.getByRole("button", { name: "Review restore" }).click();
  await expect(restore.getByLabel("Type `shop` to go on:")).toBeVisible();
  await visit("restore-review");
  await restore.getByRole("button", { name: "Delete..." }).click();
  await visit("restore-delete");
  // Esc takes back the question first, as on the desktop; the dialog stays.
  await page.keyboard.press("Escape");
  await expect(restore.getByRole("button", { name: "Delete..." })).toBeEnabled();
  await close();
  await command(page, "backup history");
  await expect(dialog(page, "Backup history")).toContainText("Analytics / shop");
  await visit("backup-history");
  await close();

  await command(page, "AI assistant");
  const ai = page.getByRole("complementary", { name: "History and AI assistant" });
  await ai.getByRole("combobox", { name: "Assistant provider" }).selectOption("ollama");
  await ai.getByRole("combobox", { name: "Assistant model" }).selectOption("fake-model");
  llm.reply = [
    "It removes the customers without orders.\n```sql\nDELETE FROM customers c\nWHERE NOT EXISTS (SELECT 1 FROM orders o WHERE o.customer_id = c.id);\n```",
  ];
  await ai.getByRole("textbox", { name: "What you want" }).fill("delete customers without orders");
  await ai.getByRole("checkbox", { name: /share up to 5 result rows/ }).check();
  await visit("ai-ask");
  await ai.getByRole("button", { name: "Show what is sent" }).click();
  await expect(dialog(page, "What will be sent")).toBeVisible();
  await visit("ai-preview");
  await close();
  await ai.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(ai.getByLabel("SQL of the reply")).toBeVisible();
  await visit("ai-reply");
  await ai.locator("summary", { hasText: "Inline suggestions" }).click();
  await ai.getByRole("checkbox", { name: /Suggest completions as I type/ }).check();
  await ai.getByRole("combobox", { name: "Inline suggestions provider" }).selectOption("ollama");
  await ai.getByRole("combobox", { name: "Inline suggestions model" }).selectOption("fake-model");
  await ai.locator("summary", { hasText: "Inline suggestions" }).scrollIntoViewIfNeeded();
  await visit("ai-inline");
  llm.reply = ["customers\nWHERE plan = 'Pro'"];
  await app.write("");
  await page.keyboard.type("SELECT * FROM ");
  await expect(page.locator(".sql-ghost")).toBeVisible();
  await visit("ghost");

  await page.keyboard.press("ControlOrMeta+k");
  await visit("palette");
  await close();
  await command(page, "keyboard shortcuts");
  await visit("shortcuts");
  await close();
  await command(page, "settings");
  await visit("settings");
  await close();
  await app.instance("Analytics").click({ button: "right" });
  await visit("instance-menu");
  await page.getByRole("menuitem", { name: "Delete" }).click();
  await visit("delete-connection");
  await close();
}
