// Each test has a server of its own (fresh data directory) and what the pages are asked to do.
import { expect, test as base, type Locator, type Page } from "@playwright/test";
import { Api } from "./api.ts";
import type { Login } from "./databases.ts";
import { FakeLlm } from "./llm.ts";
import { Server } from "./server.ts";

export { expect };

export const test = base.extend<{
  /** The server's `fathom.toml`. */
  config: string;
  /** Environment of the server, over the usual one. */
  serverEnv: Record<string, string>;
  server: Server;
  api: Api;
  /** A model provider of the test's own (point the server at it with `serverEnv`). */
  llm: FakeLlm;
}>({
  llm: async ({}, use) => {
    const llm = await FakeLlm.start();
    await use(llm);
    await llm.stop();
  },
  config: "",
  serverEnv: {},
  server: async ({ config, serverEnv }, use, info) => {
    const server = await Server.start(config, serverEnv);
    await use(server);
    if (info.status !== info.expectedStatus) {
      await info.attach("server.log", { body: server.log, contentType: "text/plain" });
    }
    await server.stop();
  },
  api: async ({ server }, use) => {
    const api = await Api.connect(server);
    await use(api);
    api.close();
  },
  // Nothing may be loaded from another host, and no page may report an error.
  // Depending on the server here keeps it running until a failing test's screenshot is taken.
  contextOptions: async ({ contextOptions, server }, use) => {
    await use({ ...contextOptions, baseURL: server.origin });
  },
  page: async ({ page }, use) => {
    const problems: string[] = [];
    page.on("pageerror", (error) => problems.push(error.message));
    page.on("console", (message) => {
      if (message.text().includes("Content Security Policy")) problems.push(message.text());
    });
    page.on("request", (request) => {
      if (!request.url().startsWith("http://127.0.0.1:")) problems.push(`request to ${request.url()}`);
    });
    await use(page);
    expect(problems).toEqual([]);
  },
});

export class App {
  constructor(readonly page: Page) {}

  get editor(): Locator {
    return this.page.getByRole("textbox", { name: "SQL editor" });
  }

  get tree(): Locator {
    return this.page.getByRole("tree", { name: "Database objects" });
  }

  /** The row of the explorer whose name is exactly this. */
  node(name: string): Locator {
    return this.tree
      .getByRole("treeitem")
      .filter({ has: this.page.locator(".label", { hasText: exactly(name) }) });
  }

  get status(): Locator {
    return this.page.locator("footer.status");
  }

  get results(): Locator {
    return this.page.getByRole("region", { name: "Results" });
  }

  get grid(): Locator {
    return this.page.getByRole("grid", { name: "Query results" });
  }

  cell(text: string): Locator {
    return this.grid.getByRole("gridcell", { name: text, exact: true });
  }

  get popup(): Locator {
    return this.page.getByRole("listbox", { name: "Suggestions" });
  }

  get database(): Locator {
    return this.page.getByRole("combobox", { name: "Database of this tab" });
  }

  async goto(server: Server): Promise<void> {
    await this.page.goto(server.url);
    await expect(this.page.getByRole("navigation", { name: "Explorer" })).toBeVisible();
  }

  /** The row of a connection, whatever marks follow its name. */
  instance(name: string): Locator {
    const label = new RegExp(`^${escaped(name)}( \\(.*\\))?$`);
    return this.tree.getByRole("treeitem").filter({ has: this.page.locator(".label", { hasText: label }) });
  }

  async connect(name: string): Promise<void> {
    await this.instance(name).locator(".label").click();
    await expect(this.status).toContainText(`Connected to \`${name}\``);
    await expect(this.editor).toBeVisible();
  }

  /** Puts the text in the editor in place of what is there. */
  async write(sql: string): Promise<void> {
    await this.editor.click();
    await this.page.keyboard.press("ControlOrMeta+a");
    await this.page.keyboard.press("Backspace");
    await this.page.keyboard.insertText(sql);
  }

  /** Switches the tab's database and waits until it is open. */
  async switchTo(database: string): Promise<void> {
    await this.database.selectOption(database);
    await expect(this.database).toHaveValue(database);
    await expect(this.page.locator(".toolbar")).not.toContainText(/Opening|not open/);
  }

  async run(sql: string): Promise<void> {
    await this.write(sql);
    await this.page.keyboard.press("ControlOrMeta+Enter");
  }

  /** The schema of the selected tab is loaded once its explorer rows are there. */
  async schemaReady(table: string): Promise<void> {
    await expect(this.node(table)).toBeVisible();
  }
}

const escaped = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

export function exactly(text: string): RegExp {
  return new RegExp(`^${escaped(text)}$`);
}

/** A page with one connection made and open. */
export async function connected(page: Page, server: Server, api: Api, login: Login): Promise<App> {
  await api.save(login);
  const app = new App(page);
  await app.goto(server);
  await app.connect(login.profile.name);
  return app;
}

/** A dialog by its title. */
export const dialog = (page: Page, name: string) => page.getByRole("dialog", { name, exact: true });

/** Opens the command palette and runs the first thing found. */
export async function command(page: Page, query: string): Promise<void> {
  await page.getByRole("button", { name: /^Command palette/ }).click();
  await page.getByRole("combobox", { name: "Search commands, tables and queries" }).fill(query);
  await page.keyboard.press("Enter");
}
