// Talks to the running compose example through its TLS proxy: the page, the WebSocket upgrade,
// the token and Origin checks, a query, an export to S3, and a backup and restore with the
// image's own tools. Node 22+; NODE_EXTRA_CA_CERTS names the certificate.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";

const base = process.env.FATHOM_URL ?? "https://localhost:8443";
const ws = `${base.replace("http", "ws")}/ws`;
const token = readFileSync(new URL("secrets/fathom_token", import.meta.url), "utf8").trim();
const version = Number(
  /PROTOCOL_VERSION = (\d+)/.exec(
    readFileSync(new URL("../backends/protocol/typescript/protocol.ts", import.meta.url), "utf8"),
  )[1],
);

async function ready() {
  for (let i = 0; ; i++) {
    const response = await fetch(`${base}/healthz`).catch((e) => e);
    if (response.ok) return;
    if (i === 120) throw new Error(`the server never answered: ${response.cause ?? response.status}`);
    await new Promise((resolve) => setTimeout(resolve, 1000));
  }
}

/** A socket that has said hello; `next(name)` waits for that event. */
async function open(secret, origin = base) {
  const socket = new WebSocket(ws, { headers: { origin } });
  const events = [];
  let wake = () => {};
  let pieces = "";
  const first = new Promise((resolve, reject) => {
    socket.onerror = () => reject(new Error("refused"));
    socket.onopen = () => socket.send(JSON.stringify({ Hello: { version, token: secret } }));
    socket.onmessage = (message) => {
      let frame = JSON.parse(message.data);
      if (frame.Chunk) {
        pieces += frame.Chunk.part;
        if (!frame.Chunk.last) return;
        [frame, pieces] = [JSON.parse(pieces), ""];
      }
      if (frame.Event) {
        events.push(frame.Event);
        wake();
      } else resolve(frame);
    };
  });
  const welcome = await first;
  return {
    socket,
    welcome,
    send: (command) => socket.send(JSON.stringify({ Command: command })),
    async next(name) {
      for (;;) {
        const at = events.findIndex((e) => e[name] !== undefined);
        if (at >= 0) return events.splice(at, 1)[0][name];
        await new Promise((resolve, reject) => {
          const timer = setTimeout(() => reject(new Error(`no ${name} event`)), 60_000);
          wake = () => (clearTimeout(timer), resolve());
        });
      }
    },
  };
}

const ok = (result) => {
  assert.ok(result && "Ok" in result, JSON.stringify(result));
  return result.Ok;
};

await ready();
const page = await fetch(base);
assert.match(await page.text(), /<div id="app">/);
assert.match(page.headers.get("content-security-policy"), /script-src 'self' 'wasm-unsafe-eval';/);
assert.ok(page.headers.get("strict-transport-security"));

const wrong = await open("not-the-token");
assert.ok(wrong.welcome.Rejected, "a wrong token is refused");
await assert.rejects(open(token, "https://elsewhere.example"), "another site's page is refused");

const front = await open(token);
assert.equal(front.welcome.Welcome.host.hosted, true);
front.send("LoadConnections");
const [shop] = ok(await front.next("Connections"));
assert.equal(shop.name, "Shop");

// The database may still be starting.
let session;
for (let i = 0; session === undefined; i++) {
  front.send({ Connect: shop.id });
  const { result } = await front.next("Connected");
  if ("Ok" in result) session = result.Ok;
  else if (i === 60) throw new Error(result.Err);
  else await new Promise((resolve) => setTimeout(resolve, 1000));
}
const run = async (text) => {
  front.send({ Execute: { tab: 1, session, connection: shop.id, text } });
  return ok((await front.next("QueryFinished")).result);
};
await run("DROP TABLE IF EXISTS smoke");
await run("CREATE TABLE smoke AS SELECT g AS id FROM generate_series(1, 1000) g");

for (let i = 0; ; i++) {
  front.send({ TestDestination: "Archive" });
  const { result } = await front.next("DestinationTested");
  if ("Ok" in result) break;
  if (i === 60) throw new Error(result.Err);
  await new Promise((resolve) => setTimeout(resolve, 1000));
}

const folder = `smoke-${Date.now()}`;
front.send({
  StartExport: {
    job: 1,
    session,
    tab: null,
    confirmed: false,
    connection: shop.id,
    database: "shop",
    source: { Table: { schema: "public", table: "smoke" } },
    destination: "Archive",
    folder,
    name: "smoke",
    format: "Csv",
    table: null,
  },
});
const exported = (await front.next("ExportFinished")).outcome;
assert.equal(exported.Done?.rows, "1000", JSON.stringify(exported));

front.send({
  StartBackup: {
    job: 2,
    request: {
      connection: shop.id,
      database: "shop",
      destination: "Archive",
      folder,
      content: "full",
      tables: [],
      format: "",
    },
  },
});
const backup = (await front.next("BackupFinished")).outcome;
assert.ok(backup.Done, JSON.stringify(backup));

const copy = `smoke_${Date.now()}`;
front.send({
  StartRestore: {
    job: 3,
    request: {
      destination: "Archive",
      path: backup.Done.path,
      connection: shop.id,
      database: copy,
      mode: "NewDatabase",
      confirmation: null,
      owners: false,
    },
  },
});
const restored = (await front.next("RestoreFinished")).outcome;
assert.ok(restored.Done, JSON.stringify(restored));
await run(`DROP DATABASE ${copy}`);

front.socket.close();
wrong.socket.close();
console.log("smoke test passed");
