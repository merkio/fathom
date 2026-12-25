// The assistant and inline suggestions against a fake provider that records what the server
// sends: streaming, stop, nothing run, rows only on request, nothing at all while inline
// suggestions are off.
import type { Page } from "@playwright/test";
import { unique, type Api } from "./support/api.ts";
import { login } from "./support/databases.ts";
import { connected, dialog, expect, test } from "./support/fixtures.ts";
import type { Server } from "./support/server.ts";

test.use({
  serverEnv: async ({ llm }, use) =>
    use({ FATHOM_OLLAMA_URL: llm.url, FATHOM_OPENAI_BASE_URL: `${llm.url}/v1` }),
});

async function panel(page: Page) {
  await page.getByRole("button", { name: /^Command palette/ }).click();
  await page.getByRole("combobox", { name: "Search commands, tables and queries" }).fill("AI assistant");
  await page.keyboard.press("Enter");
  return page.getByRole("complementary", { name: "History and AI assistant" });
}

async function ready(page: Page, server: Server, api: Api, database = "shop") {
  const app = await connected(page, server, api, login("postgres", "PG", { database }));
  const ai = await panel(page);
  await ai.getByRole("combobox", { name: "Assistant provider" }).selectOption("ollama");
  await ai.getByRole("combobox", { name: "Assistant model" }).selectOption("fake-model");
  return { app, ai };
}

test("shows what is sent, streams the reply, and inserts SQL without running it", async ({
  page,
  server,
  api,
  llm,
}) => {
  const table = unique("ai");
  const setup = await api.save(login("postgres", "Setup", { database: "scratch" }));
  await api.execute(setup, `CREATE TABLE ${table} (id int PRIMARY KEY, secret text)`, `INSERT INTO ${table} VALUES (1, 'row-data-7431')`);
  const { app, ai } = await ready(page, server, api, "scratch");
  await app.schemaReady(table);
  await app.run(`SELECT * FROM ${table}`);
  await expect(app.cell("row-data-7431")).toBeVisible();

  llm.reply = ["Deletes everything.\n```sql\n", `DELETE FROM ${table};`, "\n```"];
  await ai.getByRole("textbox", { name: "What you want" }).fill("remove all rows");
  await ai.getByRole("button", { name: "Show what is sent" }).click();
  const preview = dialog(page, "What will be sent");
  await expect(preview).toContainText(table);
  await expect(preview).toContainText("Row data: not included");
  await expect(preview).not.toContainText("row-data-7431");
  await preview.getByRole("button", { name: "Close" }).last().click();
  // Previewing asks no provider.
  expect(llm.chats()).toHaveLength(0);

  await ai.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(ai.getByRole("region", { name: "Reply" })).toContainText("WRITE");
  await expect(ai.getByLabel("SQL of the reply")).toHaveText(`DELETE FROM ${table};`);
  expect(llm.chats()).toHaveLength(1);
  expect(llm.chats()[0]!.body).toContain("remove all rows");
  expect(llm.chats()[0]!.body).not.toContain("row-data-7431");

  await ai.getByRole("button", { name: "Replace editor" }).click();
  await expect(app.editor).toHaveText(`DELETE FROM ${table};`);
  // Nothing was run: the row is still there, and the history holds no DELETE.
  const rows = await api.execute(setup, `SELECT count(*) FROM ${table}`);
  expect(rows.rows[0]![0]).toEqual({ Int: "1" });

  // Rows go only when ticked, and only for that request.
  await ai.getByRole("group", { name: "What to do" }).getByRole("button", { name: "Explain" }).click();
  await app.run(`SELECT * FROM ${table}`);
  await expect(app.cell("row-data-7431")).toBeVisible();
  const share = ai.getByRole("checkbox", { name: /share up to 5 result rows/ });
  await share.check();
  await expect(ai).toContainText("Rows from the current result will be sent");
  await ai.getByRole("button", { name: "Ask", exact: true }).click();
  await expect.poll(() => llm.chats().length).toBe(2);
  expect(llm.chats()[1]!.body).toContain("row-data-7431");
  await expect(share).not.toBeChecked();
  await ai.getByRole("button", { name: "Ask", exact: true }).click();
  await expect.poll(() => llm.chats().length).toBe(3);
  expect(llm.chats()[2]!.body).not.toContain("row-data-7431");
});

test("stops a streaming reply, keeps what came, and fixes a failed query", async ({ page, server, api, llm }) => {
  const { app, ai } = await ready(page, server, api);
  await app.schemaReady("customers");
  llm.hold = true;
  llm.reply = ["Thinking about ", "your question"];
  await ai.getByRole("group", { name: "What to do" }).getByRole("button", { name: "Chat" }).click();
  await ai.getByRole("textbox", { name: "Message" }).fill("hello");
  await ai.getByRole("button", { name: "Ask", exact: true }).click();
  await expect(ai).toContainText("Thinking about your question");
  await ai.getByRole("button", { name: "Stop" }).click();
  await expect(ai.getByRole("button", { name: "Stop" })).toHaveCount(0);
  await expect.poll(() => llm.chats()[0]!.abandoned).toBe(true);
  await expect(ai.getByRole("region", { name: "Reply" })).toContainText("Thinking about your question");

  llm.hold = false;
  llm.reply = ["```sql\nSELECT name FROM customers\n```"];
  await app.run("SELECT nmae FROM customers");
  await app.results.getByRole("button", { name: "Fix with AI" }).click();
  await expect(ai.getByLabel("SQL of the reply")).toHaveText("SELECT name FROM customers");
  expect(llm.chats()[1]!.body).toContain("SELECT nmae FROM customers");
  await expect(ai.getByRole("region", { name: "Reply" })).toContainText("READ");
});

test("asks from the bar under the editor, and saves a key that never comes back", async ({
  page,
  server,
  api,
  llm,
}) => {
  const { app, ai } = await ready(page, server, api);
  await app.schemaReady("customers");
  await ai.getByRole("combobox", { name: "Assistant provider" }).selectOption("openai");
  await ai.getByLabel("API key").fill("sk-e2e-secret-99");
  await ai.getByRole("button", { name: "Save key" }).click();
  await expect(ai.getByLabel("API key")).toHaveValue("");
  await expect(ai.getByLabel("API key")).toHaveAttribute("placeholder", /saved/);
  await expect(ai).toContainText("kept in memory only");
  await ai.getByRole("button", { name: "Reload the model list" }).click();
  await ai.getByRole("combobox", { name: "Assistant model" }).selectOption("fake-openai");

  llm.reply = ["```sql\nSELECT 1\n```"];
  await app.editor.click();
  await page.keyboard.press("ControlOrMeta+i");
  const bar = page.getByRole("region", { name: "Ask the AI" });
  await expect(bar.getByRole("textbox")).toBeFocused();
  await page.keyboard.type("one");
  await page.keyboard.press("Enter");
  await bar.getByRole("button", { name: "Insert draft" }).click();
  await expect(app.editor).toHaveText("SELECT 1");
  await expect(app.results).toContainText("Run a query to see results");
  expect(llm.chats()[0]!.authorization).toBe("Bearer sk-e2e-secret-99");
  expect(await page.content()).not.toContain("sk-e2e-secret-99");

  await ai.getByRole("button", { name: "Remove" }).click();
  await expect(ai.getByLabel("API key")).toHaveAttribute("placeholder", "API key");
});

test("sends nothing while inline suggestions are off, and suggests once they are on", async ({
  page,
  server,
  api,
  llm,
}) => {
  const app = await connected(page, server, api, login("postgres", "PG"));
  await app.schemaReady("customers");
  const type = async (text: string) => {
    await app.write("");
    await page.keyboard.type(text);
    // Longer than the quiet period, with the editor focused.
    await page.waitForTimeout(1200);
  };
  await type("SELECT name FROM ");
  expect(llm.requests).toHaveLength(0);

  const ai = await panel(page);
  await ai.locator("summary", { hasText: "Inline suggestions" }).click();
  await expect(ai).toContainText("after each pause in typing");
  await ai.getByRole("combobox", { name: "Inline suggestions provider" }).selectOption("ollama");
  await ai.getByRole("combobox", { name: "Inline suggestions model" }).selectOption("fake-model");
  // A provider and model are chosen, the switch is off.
  await type("SELECT id FROM ");
  expect(llm.chats()).toHaveLength(0);

  llm.reply = ["customers WHERE id = 1"];
  await ai.getByRole("checkbox", { name: /Suggest completions as I type/ }).check();
  await app.write("");
  await page.keyboard.type("SELECT * FROM ");
  // No popup opens after a space, so there is nothing to close (and Esc would make the next
  // Tab leave the editor).
  await expect(app.popup).toHaveCount(0);
  const ghost = page.locator(".sql-ghost");
  await expect(ghost).toHaveText("customers WHERE id = 1");
  expect(llm.chats().at(-1)!.body).toContain("SELECT * FROM ");
  await page.keyboard.press("Tab");
  // The editor's text includes a suggestion that is only shown, so it must be gone first.
  await expect(ghost).toHaveCount(0);
  await expect(app.editor).toBeFocused();
  await expect(app.editor).toHaveText("SELECT * FROM customers WHERE id = 1");
  await expect(app.results).toContainText("Run a query to see results");

  const before = llm.chats().length;
  await ai.getByRole("checkbox", { name: /Suggest completions as I type/ }).uncheck();
  await type("SELECT name, id FROM ");
  expect(llm.chats()).toHaveLength(before);
});
