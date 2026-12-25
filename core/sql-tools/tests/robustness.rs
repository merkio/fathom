//! Property test: whatever the text and wherever the cursor, completion, signature help and
//! diagnostics answer without panicking, and every range they return fits the text.
//!
//! The inputs come from a seeded generator, so a failure names the seed that reproduces it.

use domain::{
    Catalog, Column, DataType, Dialect, ForeignKey, Schema, SchemaTree, Table, TableKind,
};
use sql_tools::{CompletionRequest, Engine, Options};

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const PIECES: &[&str] = &[
    "SELECT",
    "select",
    "FROM",
    "WHERE",
    "JOIN",
    "ON",
    "USING",
    "WITH",
    "RECURSIVE",
    "AS",
    "AND",
    "OR",
    "NOT",
    "IN",
    "UNION",
    "ALL",
    "EXCEPT",
    "INSERT",
    "INTO",
    "VALUES",
    "UPDATE",
    "SET",
    "DELETE",
    "ALTER",
    "TABLE",
    "DROP",
    "CREATE",
    "INDEX",
    "VIEW",
    "TRUNCATE",
    "CALL",
    "CAST",
    "OVER",
    "WINDOW",
    "GROUP",
    "ORDER",
    "BY",
    "HAVING",
    "LIMIT",
    "RETURNING",
    "CONFLICT",
    "DUPLICATE",
    "KEY",
    "LATERAL",
    "EXPLAIN",
    "count",
    "coalesce",
    "customers",
    "orders",
    "c",
    "o",
    "id",
    "name",
    "customer_id",
    "public",
    "x",
    "*",
    ".",
    ",",
    "(",
    ")",
    "(",
    ")",
    ";",
    "=",
    "<",
    "+",
    "-",
    "'",
    "\"",
    "`",
    "--",
    "/*",
    "*/",
    "$$",
    "$1",
    "::",
    ":",
    "@",
    "#",
    "[",
    "]",
    "{",
    "\\",
    "é",
    "日本",
    "İ",
    "ß",
    "😀",
    "\u{0}",
    "\n",
    " ",
    " ",
    " ",
    " ",
    " ",
    "1",
    "2.5",
    "_",
    "usad",
    "->",
];

fn text(random: &mut Random) -> String {
    let mut out = String::new();
    for _ in 0..random.below(40) {
        if random.below(8) == 0 {
            // Any character at all.
            out.extend(char::from_u32(random.below(0x3000) as u32));
        } else {
            out.push_str(PIECES[random.below(PIECES.len())]);
        }
        if random.below(2) == 0 {
            out.push(' ');
        }
    }
    out
}

fn schema() -> SchemaTree {
    let column = |name: &str| Column {
        name: name.into(),
        data_type: DataType::new("int"),
        nullable: false,
        default: None,
    };
    let mut customers = Table::new("customers", TableKind::Table);
    customers.columns = vec![column("id"), column("name"), column("İd"), column("日本")];
    customers.primary_key = vec!["id".into()];
    let mut orders = Table::new("orders", TableKind::View);
    orders.columns = vec![column("id"), column("customer_id")];
    orders.foreign_keys = vec![ForeignKey {
        name: "f".into(),
        columns: vec!["customer_id".into()],
        referenced_schema: Some("public".into()),
        referenced_table: "customers".into(),
        referenced_columns: vec!["id".into()],
    }];
    SchemaTree {
        search_path: vec!["public".into()],
        catalogs: vec![Catalog {
            name: "app".into(),
            schemas: vec![Schema {
                name: "public".into(),
                tables: vec![customers, orders],
            }],
        }],
    }
}

fn dialects() -> Vec<Dialect> {
    ["postgres", "mysql", "sqlite", "clickhouse"]
        .into_iter()
        .map(|name| Dialect {
            name,
            identifier_quote: if matches!(name, "mysql" | "clickhouse") {
                '`'
            } else {
                '"'
            },
            ..Dialect::ANSI
        })
        .collect()
}

fn check(engine: &Engine, sql: &str, cursor: usize) {
    let request = CompletionRequest {
        sql: sql.to_owned(),
        cursor,
        options: Options {
            table_aliases: true,
            snippets: true,
            ..Options::default()
        },
    };
    let fits = |r: &std::ops::Range<usize>, text: &str| text.get(r.clone()).is_some();
    for s in engine.complete(&request).suggestions {
        assert!(fits(&s.range, sql), "range {:?}", s.range);
        for m in &s.matches {
            assert!(fits(m, s.display()), "match {m:?} of {:?}", s.display());
        }
        for p in &s.placeholders {
            assert!(fits(p, &s.text), "placeholder {p:?} of {:?}", s.text);
        }
    }
    if let Some(help) = engine.signature_help(&request) {
        assert!(help.params.iter().all(|p| fits(p, &help.label)));
        assert!(help.active.is_none_or(|a| a < help.params.len()));
    }
    for d in engine.diagnose(&request) {
        assert!(fits(&d.range, sql), "diagnostic {:?}", d.range);
    }
}

#[test]
fn arbitrary_text_and_cursors_never_panic() {
    let schema = schema();
    let engines: Vec<Engine> = dialects()
        .into_iter()
        .flat_map(|d| [Engine::new(Some(&schema), d), Engine::new(None, d)])
        .collect();
    let seeds: u64 = if cfg!(debug_assertions) {
        6_000
    } else {
        100_000
    };
    for seed in 1..=seeds {
        let mut random = Random(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let sql = text(&mut random);
        let engine = &engines[random.below(engines.len())];
        // Including offsets inside a character and past the end.
        let cursor = random.below(sql.len() + 3);
        let result = std::panic::catch_unwind(|| check(engine, &sql, cursor));
        assert!(result.is_ok(), "seed {seed}: cursor {cursor} in {sql:?}");
    }
}

#[test]
fn deep_nesting_and_long_chains_are_survived() {
    let engine = Engine::new(Some(&schema()), dialects()[0]);
    let cases = [
        "(".repeat(20_000),
        "SELECT (".repeat(3_000),
        "SELECT * FROM (".repeat(3_000),
        format!("SELECT 1{}", " UNION SELECT 1".repeat(5_000)),
        format!("WITH {}z AS (SELECT 1) SELECT * FROM z", {
            let mut ctes = String::from("c0 AS (SELECT * FROM customers), ");
            for i in 1..200 {
                // Each selects twice from the one before: exponential without care.
                ctes.push_str(&format!(
                    "c{i} AS (SELECT * FROM c{} a, c{} b), ",
                    i - 1,
                    i - 1
                ));
            }
            ctes
        }),
        format!("SELECT {} FROM customers", "a.".repeat(5_000)),
    ];
    for sql in &cases {
        check(&engine, sql, sql.len());
        check(&engine, sql, sql.len() / 2);
    }
}
