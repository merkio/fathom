import { Api, unique } from "./support/api.ts";
import { address, ADMIN_PASSWORD, LIMITED_PASSWORD, login } from "./support/databases.ts";
import { App, connected, expect, test } from "./support/fixtures.ts";

test.describe("the token", () => {
  test("is asked for when missing, and a wrong one is refused", async ({ page, server }) => {
    await page.goto(server.origin);
    const field = page.getByLabel("Access token");
    await expect(field).toBeFocused();
    await field.fill("not-the-token");
    await field.press("Enter");
    await expect(page.getByRole("alert")).toContainText("did not accept this access token");

    await field.fill(server.token);
    await page.getByRole("button", { name: "Connect" }).click();
    await expect(page.getByRole("navigation", { name: "Explorer" })).toBeVisible();
    // Kept for this tab only, and nowhere that outlives it.
    await page.reload();
    await expect(page.getByRole("navigation", { name: "Explorer" })).toBeVisible();
    expect(await page.evaluate(() => JSON.stringify(localStorage))).not.toContain(server.token);
    expect((await page.context().cookies()).length).toBe(0);
  });

  test("given in the address of an open token page is taken too", async ({ page, server }) => {
    await page.goto(server.origin);
    await expect(page.getByLabel("Access token")).toBeVisible();
    await page.goto(server.url);
    await expect(page.getByRole("navigation", { name: "Explorer" })).toBeVisible();
    expect(page.url()).toBe(`${server.origin}/`);
  });

  test("is taken from the address and removed from it", async ({ page, server }) => {
    await page.goto(server.url);
    await expect(page.getByRole("navigation", { name: "Explorer" })).toBeVisible();
    expect(page.url()).toBe(`${server.origin}/`);
  });

  test("that is wrong in the address leads to the token page", async ({ page, server }) => {
    await page.goto(`${server.origin}/#token=wrong`);
    await expect(page.getByRole("alert")).toContainText("did not accept this access token");
    expect(page.url()).toBe(`${server.origin}/`);
  });
});

test.describe("connections", () => {
  test("are added, tested, connected, edited and deleted", async ({ page, server }) => {
    const app = new App(page);
    await app.goto(server);
    const at = address("postgres");
    await page.getByRole("button", { name: "Add a database instance" }).last().click();
    const form = page.getByRole("dialog", { name: "Add database instance" });
    await expect(form.getByLabel("Database engine").locator("option")).toHaveText([
      "clickhouse",
      "mysql",
      "postgres",
    ]);
    await form.getByLabel("Database engine").selectOption("postgres");
    await form.getByLabel("Instance name").fill("Shop");
    await form.getByLabel("Host").fill(at.host);
    await form.getByLabel("Port").fill(String(at.port));
    await form.getByLabel("Database (optional)").fill("shop");
    await form.getByLabel("Username").fill("postgres");
    await form.getByLabel("Password").fill("wrong");
    await expect(form).toContainText("kept in memory only");

    await form.getByRole("button", { name: "Test connection" }).click();
    await expect(form.getByRole("alert")).toContainText("rejected the user name or password");
    await form.getByLabel("Password").fill(ADMIN_PASSWORD);
    await form.getByRole("button", { name: "Test connection" }).click();
    await expect(form.getByRole("status")).toContainText("Connection successful");

    await form.getByRole("button", { name: "Connect & choose databases" }).click();
    const instances = page.getByRole("dialog", { name: "Database instances" });
    await expect(instances.getByRole("checkbox", { name: "empty_db" })).toBeChecked();
    await instances.getByRole("checkbox", { name: "wide" }).uncheck();
    await instances.getByRole("button", { name: "Save visibility" }).click();
    await expect(app.node("shop")).toBeVisible();
    await expect(app.node("wide")).toHaveCount(0);

    await app.node("Shop").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Disconnect" }).click();
    await expect(app.node("shop")).toHaveCount(0);

    await app.node("Shop").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Edit..." }).click();
    const edit = page.getByRole("dialog", { name: "Edit database instance" });
    await expect(edit.getByLabel("Password")).toHaveValue("");
    await edit.getByLabel("Instance name").fill("Shop renamed");
    await edit.getByRole("tab", { name: "TLS / SSL and options" }).click();
    await edit.getByLabel("TLS mode").selectOption("disable");
    await expect(edit.getByLabel("Driver options")).toHaveValue("sslmode=disable");
    await edit.getByLabel("Driver options").fill("sslmode=disable\nsslrootcert=/etc/passwd");
    await edit.getByRole("button", { name: "Save" }).click();
    // A front end of a server may not name files on it.
    await expect(edit.getByRole("alert")).toContainText("names something on the server");
    await edit.getByLabel("Driver options").fill("sslmode=disable");
    await edit.getByRole("tab", { name: "Connection" }).click();
    await edit.getByLabel("Read-only").check();
    await edit.getByRole("button", { name: "Save" }).click();
    await expect(edit).toHaveCount(0);
    // The stored password still works.
    await app.connect("Shop renamed");

    await app.node("Shop renamed (read-only)").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Delete" }).click();
    // Asked first: keeping it keeps it.
    const question = page.getByRole("dialog", { name: "Delete connection?" });
    await question.getByRole("button", { name: "Keep it" }).click();
    await expect(app.node("Shop renamed (read-only)")).toBeVisible();
    await app.node("Shop renamed (read-only)").click({ button: "right" });
    await page.getByRole("menuitem", { name: "Delete" }).click();
    await question.getByRole("button", { name: "Delete connection" }).click();
    await expect(page.getByRole("tree").getByRole("treeitem")).toHaveCount(0);
    await expect(page.getByText("No instances yet.")).toBeVisible();
  });

  for (const engine of ["postgres", "mysql", "clickhouse"] as const) {
    test(`list every database, empty ones included (${engine})`, async ({ page, server, api }) => {
      const app = await connected(page, server, api, login(engine, "All"));
      for (const name of ["shop", "empty_db", "hidden"]) await expect(app.node(name)).toBeVisible();
      await app.node("empty_db").locator(".twisty").click();
      await expect(app.node("No tables.")).toBeVisible();
    });

    test(`list a restricted user's databases only (${engine})`, async ({ page, server, api }) => {
      const app = await connected(page, server, api, login(engine, "Limited", { limited: true }));
      await expect(app.node("shop")).toBeVisible();
      await expect(app.node("empty_db")).toBeVisible();
      await expect(app.node("hidden")).toHaveCount(0);
      await app.node("empty_db").locator(".twisty").click();
      await expect(app.node("No tables.")).toBeVisible();
    });
  }

  test("show databases without access only under All databases", async ({ page, server, api }) => {
    const app = await connected(page, server, api, login("postgres", "PG", { limited: true }));
    await page.getByRole("checkbox", { name: "All databases" }).check();
    await expect(app.node("hidden")).toContainText("no access");
    await app.node("hidden").locator(".twisty").click();
    await expect(app.node("You may not open this database.")).toBeVisible();
    await page.getByRole("checkbox", { name: "All databases" }).uncheck();
    await expect(app.node("hidden")).toHaveCount(0);
  });
});

test.describe("connections declared in fathom.toml", () => {
  test.use({
    config: async ({}, use) => {
      const at = address("postgres");
      await use(
        `[[connection]]\nname = "Declared"\ndriver = "postgres"\nhost = "${at.host}"\nport = ${at.port}\n` +
          `database = "shop"\nuser = "limited"\npassword = { env = "E2E_DECLARED_PASSWORD" }\n\n` +
          `[[connection]]\nname = "Broken"\ndriver = "sqlite"\nhost = "local"\n`,
      );
    },
    serverEnv: { E2E_DECLARED_PASSWORD: LIMITED_PASSWORD },
  });

  test("are read-only, explain mistakes and connect", async ({ page, server }) => {
    const app = new App(page);
    await app.goto(server);
    await expect(page.getByRole("alert")).toContainText("Broken");
    await app.node("Declared (declared)").click({ button: "right" });
    await expect(page.getByRole("menuitem", { name: "Declared in fathom.toml" })).toBeDisabled();
    await expect(page.getByRole("menuitem", { name: "Edit..." })).toHaveCount(0);
    await expect(page.getByRole("menuitem", { name: "Delete" })).toHaveCount(0);
    await page.keyboard.press("Escape");
    await app.node("Declared (declared)").locator(".label").click();
    await expect(app.status).toContainText("Connected to `Declared`");
    await expect(app.node("shop")).toBeVisible();
  });
});

test.describe("SQLite on a server", () => {
  test("is not offered, and refused when a raw message asks for it", async ({ page, server, api }) => {
    const app = new App(page);
    await app.goto(server);
    await page.getByRole("button", { name: "Add a database instance" }).last().click();
    await expect(page.getByLabel("Database engine").locator("option", { hasText: "sqlite" })).toHaveCount(0);
    expect(api.welcome.dialects.map((d) => d.kind)).not.toContain("sqlite");

    const profile = {
      ...login("postgres", unique("lite")).profile,
      driver_kind: "sqlite",
      host: "local",
      port: null,
      database: "/etc/hostname",
    };
    api.send({ SaveConnection: { profile, password: null } });
    const saved = await api.event<{ Err?: string }>("Saved");
    expect(saved.Err).toContain("does not open `sqlite`");
    api.send({ TestConnection: { profile, password: null } });
    const tested = await api.event<{ Err?: string }>("TestFinished");
    expect(tested.Err).toContain("does not open `sqlite`");
    const other = await Api.connect(server);
    other.send({ Connect: profile.id });
    const connectedTo = await other.event<{ result: { Err?: string } }>("Connected");
    expect(connectedTo.result.Err).toBeTruthy();
    other.close();
  });
});
