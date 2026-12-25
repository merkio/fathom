// The built module, used as a JavaScript editor uses it. Build it first (../build.sh), then:
//
//   node --test apps/sql-wasm/tests/node.test.mjs
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { initSync, SqlEngine } from "../pkg/sql_wasm.js";

initSync({ module: readFileSync(new URL("../pkg/sql_wasm_bg.wasm", import.meta.url)) });

const welcome = JSON.parse(
  readFileSync(new URL("../../../backends/protocol/fixtures/server.json", import.meta.url), "utf8"),
).Welcome.Welcome;
const dialect = { ...welcome.dialects[0], identifier_quote: "`" };

function column(name) {
  return { name, data_type: "int", nullable: false, default: null };
}

function schema(tables, columns) {
  return {
    catalogs: [
      {
        name: "db",
        schemas: [
          {
            name: "public",
            tables: Array.from({ length: tables }, (_, t) => ({
              name: t === 0 ? "orders" : `table_${t}`,
              kind: "Table",
              columns: Array.from({ length: columns }, (_, c) =>
                column(c === 0 ? "total" : `column_${c}`),
              ),
              primary_key: [],
              indexes: [],
              foreign_keys: [],
            })),
          },
        ],
      },
    ],
    search_path: ["public"],
  };
}

function engine(tree = schema(3, 3)) {
  const e = new SqlEngine(JSON.stringify(dialect));
  e.loadSchema(JSON.stringify(tree));
  return e;
}

// `String.length` and `indexOf` count UTF-16 code units, as the module must.
const request = (sql, cursor = sql.length) => JSON.stringify({ sql, cursor, options: {} });

// An emoji (two code units) and a letter with a combining mark (two code points).
const PREFIX = "SELECT '\u{1F600} e\u{301}', ";

test("completion replaces the right UTF-16 range", () => {
  const sql = `${PREFIX}tot FROM orders`;
  const cursor = sql.indexOf("tot") + 3;
  const { suggestions } = JSON.parse(engine().complete(request(sql, cursor)));
  const total = suggestions.find((s) => s.text === "total");
  assert.ok(total, JSON.stringify(suggestions.slice(0, 5)));
  assert.equal(sql.slice(total.range.start, total.range.end), "tot");
  const matched = total.matches.map((m) => total.text.slice(m.start, m.end)).join("");
  assert.equal(matched, "tot");
});

test("diagnostics, highlighting and signature help count in UTF-16", () => {
  const e = engine();
  const sql = `${PREFIX}nope FROM orders`;
  const [diagnostic] = JSON.parse(e.diagnose(request(sql)));
  assert.equal(sql.slice(diagnostic.range.start, diagnostic.range.end), "nope");

  const spans = JSON.parse(e.highlight(sql));
  const text = spans.map((s) => [sql.slice(s.range.start, s.range.end), s.class]);
  assert.deepEqual(text.slice(0, 2), [
    ["SELECT", "Keyword"],
    ["'\u{1F600} e\u{301}'", "String"],
  ]);
  assert.deepEqual(text.at(-1), ["orders", "Identifier"]);

  const call = "SELECT '\u{1F600}', SUM(";
  const help = JSON.parse(e.signatureHelp(request(call)));
  const [param] = help.params;
  assert.equal(help.label.slice(param.start, param.end), "expression");
  assert.equal(help.active, 0);
});

test("USE and reads are classified", () => {
  const e = engine();
  assert.equal(JSON.parse(e.classify("USE `shop`;")).use_database, "shop");
  assert.equal(JSON.parse(e.classify("SELECT 1")).effect, "Nothing");
  assert.equal(JSON.parse(e.classify("DELETE FROM orders")).effect, "Writes");
  assert.equal(JSON.parse(e.classify("SET x = 1")).effect, "Settings");
  assert.equal(JSON.parse(e.classify("CREATE TABLE t (a int)")).changes_schema, true);
});

test("a wrong message is an exception, not a crash", () => {
  assert.throws(() => engine().complete("not json"));
  const e = engine();
  e.loadSchema("null");
  assert.equal(JSON.parse(e.complete(request("SEL"))).schema_loading, true);
});

test("time per call with 5,000 tables, 100,000 columns and a 1,000-line script", (t) => {
  const e = new SqlEngine(JSON.stringify(dialect));
  const tree = JSON.stringify(schema(5000, 20));
  let start = performance.now();
  e.loadSchema(tree);
  t.diagnostic(`load the schema once: ${(performance.now() - start).toFixed(1)} ms`);
  const script = "SELECT total FROM orders;\n".repeat(999);
  const sql = `${script}SELECT o.tot FROM orders o JOIN table_`;
  const json = request(sql);
  const calls = {
    complete: () => e.complete(json),
    signatureHelp: () => e.signatureHelp(json),
    diagnose: () => e.diagnose(json),
    highlight: () => e.highlight(sql),
    classify: () => e.classify(sql),
  };
  for (const [name, call] of Object.entries(calls)) {
    const times = [];
    for (let i = 0; i < 100; i++) {
      start = performance.now();
      call();
      times.push(performance.now() - start);
    }
    times.sort((a, b) => a - b);
    t.diagnostic(`${name}: median ${times[50].toFixed(2)} ms, slowest ${times[99].toFixed(2)} ms`);
    // Generous: shared CI machines are slow. The numbers above are what is reported.
    assert.ok(times[50] < 100, `${name} took ${times[50]} ms`);
  }
});

test("what a result may be edited in, and what may be run again", () => {
  const tree = schema(1, 2);
  tree.catalogs[0].schemas[0].tables[0].primary_key = ["total"];
  const e = engine(tree);
  assert.deepEqual(JSON.parse(e.editableSource("select * from orders", undefined)), {
    schema: "public",
    table: "orders",
    primary_key: ["total"],
  });
  assert.equal(e.editableSource("select * from orders, orders o", undefined), "null");
  assert.equal(e.quoteIdentifier("a`b"), "`a``b`");

  const read = JSON.parse(e.classify("select count_things() from orders"));
  assert.equal(read.read_only, true);
  assert.equal(JSON.parse(e.classify("delete from orders returning *")).read_only, false);
  const temporary = JSON.parse(e.classify("create temporary table scratch (x int)"));
  assert.deepEqual(temporary.temporary_tables, ["scratch"]);
});
