//! Measures a keystroke against a large schema and a long script. The limit (5 ms) is asserted
//! in release builds only: `cargo test --release -p sql-tools --test speed -- --nocapture`.

use std::time::{Duration, Instant};

use domain::{
    Catalog, Column, DataType, Dialect, ForeignKey, Schema, SchemaTree, Table, TableKind,
};
use sql_tools::{CompletionRequest, Engine, Options};

const TABLES: usize = 5_000;
const COLUMNS: usize = 20;
const LINES: usize = 1_000;

fn schema() -> SchemaTree {
    let tables = (0..TABLES)
        .map(|t| {
            let mut table = Table::new(format!("table_{t:04}_events"), TableKind::Table);
            table.columns = (0..COLUMNS)
                .map(|c| Column {
                    name: if c == 0 {
                        "id".into()
                    } else {
                        format!("column_{c}_value")
                    },
                    data_type: DataType::new("integer"),
                    nullable: true,
                    default: None,
                })
                .collect();
            table.primary_key = vec!["id".into()];
            if t > 0 {
                table.foreign_keys = vec![ForeignKey {
                    name: "f".into(),
                    columns: vec!["column_1_value".into()],
                    referenced_schema: Some("public".into()),
                    referenced_table: format!("table_{:04}_events", t / 2),
                    referenced_columns: vec!["id".into()],
                }];
            }
            table
        })
        .collect();
    SchemaTree {
        search_path: vec!["public".into()],
        catalogs: vec![Catalog {
            name: "app".into(),
            schemas: vec![Schema {
                name: "public".into(),
                tables,
            }],
        }],
    }
}

/// A script of 1,000 lines of statements, and the statement being typed at its end.
fn script(typed: &str) -> (String, usize) {
    let mut sql = String::new();
    for line in 0..LINES - 1 {
        sql.push_str(&format!(
            "SELECT id, column_2_value FROM table_{:04}_events WHERE column_3_value > {line};\n",
            line % TABLES
        ));
    }
    let cursor = sql.len() + typed.find('|').unwrap_or(typed.len());
    sql.push_str(&typed.replacen('|', "", 1));
    (sql, cursor)
}

#[test]
fn a_keystroke_takes_under_five_milliseconds() {
    let tree = schema();
    let dialect = Dialect {
        name: "postgres",
        ..Dialect::ANSI
    };
    let started = Instant::now();
    let mut engine = Engine::new(Some(&tree), dialect);
    println!(
        "index of {TABLES} tables, {} columns: {:?} (once per load)",
        TABLES * COLUMNS,
        started.elapsed()
    );
    engine.set_recent(&vec!["SELECT id FROM table_0001_events".to_owned(); 100]);
    let cases = [
        ("tables", "SELECT * FROM tab|"),
        ("tables, all", "SELECT * FROM |"),
        ("tables, fuzzy", "SELECT * FROM te4ev|"),
        ("joins", "SELECT * FROM table_0001_events t JOIN |"),
        (
            "columns",
            "SELECT col| FROM table_0001_events a, table_0002_events b",
        ),
        (
            "join condition",
            "SELECT * FROM table_0003_events a JOIN table_0001_events b ON |",
        ),
        ("qualified", "SELECT a.| FROM table_0001_events a"),
        ("signature", "SELECT count(id, | FROM table_0001_events"),
        (
            "diagnostics",
            "SELECT nope, a.id FROM table_0001_events a JOIN missing m ON 1 = 1 ",
        ),
    ];
    let mut slowest = Duration::ZERO;
    for (name, typed) in cases {
        let (sql, cursor) = script(typed);
        let request = CompletionRequest {
            sql,
            cursor,
            options: Options {
                table_aliases: true,
                snippets: true,
                ..Options::default()
            },
        };
        let runs = 20;
        let mut times: Vec<Duration> = (0..runs)
            .map(|_| {
                let started = Instant::now();
                // What one keystroke costs: the popup, signature help and the underlines.
                let found = engine.complete(&request);
                let help = engine.signature_help(&request);
                let marks = engine.diagnose(&request);
                let elapsed = started.elapsed();
                assert!(found.suggestions.len() <= 100 && (help.is_some() || marks.len() < 100));
                elapsed
            })
            .collect();
        times.sort();
        let median = times[runs / 2];
        println!("{name:>16}: median {median:?}, max {:?}", times[runs - 1]);
        slowest = slowest.max(median);
    }
    println!("slowest median: {slowest:?}");
    if !cfg!(debug_assertions) {
        assert!(slowest < Duration::from_millis(5), "{slowest:?}");
    }
}
