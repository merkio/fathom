//! What is offered at each place in a statement.

use sql_tools::SuggestionKind;

use super::*;

#[test]
fn clauses_of_a_query() {
    for db in ALL {
        for sql in [
            "SELECT | FROM orders",
            "SELECT id, | FROM orders",
            "SELECT * FROM orders WHERE |",
            "SELECT * FROM orders WHERE total > |",
            "SELECT * FROM orders GROUP BY |",
            "SELECT * FROM orders ORDER BY |",
            "SELECT count(*) FROM orders HAVING |",
            "SELECT count(| FROM orders",
            "SELECT CASE WHEN | FROM orders",
            "SELECT sum(total) OVER (PARTITION BY |) FROM orders",
            "SELECT rank() OVER (ORDER BY |) FROM orders",
            "SELECT * FROM orders WINDOW w AS (ORDER BY |)",
        ] {
            offers(db, sql, &["customer_id"]);
        }
        offers(
            db,
            "SELECT sum(total) OVER (|) FROM orders",
            &["PARTITION BY", "ORDER BY", "total"],
        );
        offers(
            db,
            "SELECT sum(total) OVER | FROM orders WINDOW w AS (ORDER BY id)",
            &["w"],
        );
        // Nothing to name after LIMIT or AS.
        assert!(columns(db, "SELECT * FROM orders LIMIT |").is_empty());
        assert!(texts(db, "SELECT id AS | FROM orders").is_empty());
    }
}

#[test]
fn select_aliases_where_the_dialect_allows_them() {
    let cases = [
        // (clause, dialects that see the alias)
        (
            "GROUP BY",
            vec![Db::Postgres, Db::MySql, Db::Sqlite, Db::ClickHouse],
        ),
        (
            "ORDER BY",
            vec![Db::Postgres, Db::MySql, Db::Sqlite, Db::ClickHouse],
        ),
        ("HAVING", vec![Db::MySql, Db::Sqlite, Db::ClickHouse]),
        ("WHERE", vec![Db::Sqlite, Db::ClickHouse]),
    ];
    for (clause, allowed) in cases {
        for db in ALL {
            let sql = format!("SELECT total AS grand FROM orders {clause} gran|");
            assert_eq!(
                texts(db, &sql).contains(&"grand".to_owned()),
                allowed.contains(&db),
                "{db:?} {clause}"
            );
        }
    }
}

#[test]
fn join_and_on_and_using() {
    for db in ALL {
        offers(
            db,
            "SELECT * FROM orders JOIN |",
            &["customers", "products"],
        );
        offers(
            db,
            "SELECT * FROM orders o JOIN customers c ON |",
            &["o.customer_id = c.id", "total", "email"],
        );
        // A later join is not visible to an earlier condition.
        never(
            db,
            "SELECT * FROM orders o JOIN customers c ON | JOIN products p ON 1=1",
            &["sku"],
        );
        // USING takes the columns both sides have.
        assert_eq!(
            columns(db, "SELECT * FROM orders JOIN invoices USING (|)"),
            ["customer_id", "id"],
            "{db:?}"
        );
        assert_eq!(
            columns(db, "SELECT * FROM orders JOIN invoices USING (id, |)"),
            ["customer_id"],
            "{db:?}"
        );
    }
}

#[test]
fn data_changes() {
    for db in ALL {
        offers(db, "INSERT INTO |", &["customers"]);
        assert_eq!(
            columns(db, "INSERT INTO customers (|"),
            ["email", "id", "name"]
        );
        assert_eq!(
            columns(db, "INSERT INTO customers (id, |) VALUES (1, 2)"),
            ["email", "name"]
        );
        offers(
            db,
            "INSERT INTO customers (id) VALUES (|)",
            &["NULL", "DEFAULT"],
        );
        assert!(columns(db, "INSERT INTO customers (id) VALUES (|)").is_empty());
        offers(
            db,
            "INSERT INTO customers (id) SELECT | FROM orders",
            &["total"],
        );
        assert_eq!(
            columns(db, "UPDATE customers SET |"),
            ["email", "id", "name"]
        );
        assert_eq!(
            columns(db, "UPDATE customers SET name = 'x', |"),
            ["email", "id"]
        );
        offers(db, "UPDATE customers SET name = | WHERE id = 1", &["email"]);
        offers(db, "UPDATE customers SET name = 'x' WHERE |", &["email"]);
        offers(db, "DELETE FROM |", &["customers"]);
        offers(db, "DELETE FROM customers WHERE |", &["email"]);
    }
    for db in [Db::Postgres, Db::Sqlite] {
        offers(
            db,
            "DELETE FROM customers WHERE id = 1 RETURNING |",
            &["email"],
        );
        offers(
            db,
            "INSERT INTO customers (id) VALUES (1) ON CONFLICT (|",
            &["id"],
        );
        offers(
            db,
            "INSERT INTO customers (id) VALUES (1) ON CONFLICT (id) DO UPDATE SET name = excluded.|",
            &["name"],
        );
        offers(
            db,
            "UPDATE orders SET total = 1 FROM invoices i WHERE i.|",
            &["amount"],
        );
    }
    offers(
        Db::MySql,
        "INSERT INTO customers (id) VALUES (1) ON DUPLICATE KEY UPDATE |",
        &["name"],
    );
    offers(
        Db::ClickHouse,
        "ALTER TABLE orders UPDATE total = 1 WHERE |",
        &["customer_id"],
    );
}

#[test]
fn ddl_targets() {
    for db in ALL {
        for sql in [
            "ALTER TABLE |",
            "ALTER TABLE IF EXISTS |",
            "DROP TABLE |",
            "DROP TABLE orders, |",
            "TRUNCATE TABLE |",
            "CREATE INDEX i ON |",
            "CREATE UNIQUE INDEX IF NOT EXISTS i ON |",
            "CREATE TABLE t (x int REFERENCES |",
        ] {
            offers(db, sql, &["customers"]);
        }
        offers(db, "DROP VIEW |", &["recent_orders"]);
        never(db, "DROP VIEW |", &["customers"]);
        assert_eq!(
            columns(db, "CREATE INDEX i ON customers (|"),
            ["email", "id", "name"]
        );
        offers(db, "ALTER TABLE customers DROP COLUMN |", &["email"]);
        offers(db, "DROP SCHEMA |", &["audit"]);
        offers(db, "CREATE VIEW v AS SELECT | FROM customers", &["email"]);
        offers(db, "EXPLAIN SELECT | FROM customers", &["email"]);
    }
}

#[test]
fn casts_name_types() {
    offers(
        Db::Postgres,
        "SELECT total::| FROM orders",
        &["TEXT", "UUID"],
    );
    offers(Db::Postgres, "SELECT total::te|", &["text"]);
    offers(Db::MySql, "SELECT CAST(total AS |) FROM orders", &["CHAR"]);
    offers(Db::Sqlite, "SELECT CAST(total AS |) FROM orders", &["TEXT"]);
    offers(
        Db::ClickHouse,
        "SELECT CAST(total AS |) FROM orders",
        &["String"],
    );
    for db in ALL {
        assert!(columns(db, "SELECT CAST(total AS |) FROM orders").is_empty());
    }
}

#[test]
fn call_offers_routines_and_functions() {
    offers(Db::MySql, "CALL |", &["NOW("]);
}

#[test]
fn qualified_names() {
    for db in ALL {
        let home = db.home();
        assert_eq!(texts(db, "SELECT * FROM audit.|"), ["events"]);
        offers(db, &format!("SELECT * FROM {home}.|"), &["customers"]);
        assert_eq!(
            columns(db, "SELECT audit.events.| FROM audit.events"),
            ["created_at", "id", "kind"]
        );
        assert_eq!(
            columns(
                db,
                &format!("SELECT {home}.products.| FROM {home}.products")
            ),
            ["id", "sku", "title"]
        );
        assert_eq!(
            columns(db, "SELECT products.| FROM products"),
            ["id", "sku", "title"]
        );
        // Outside the search path a table is qualified.
        offers(db, "SELECT * FROM even|", &["audit.events"]);
        offers(db, "SELECT * FROM cust|", &["customers"]);
    }
    // The tab's database decides where one session sees them all.
    for db in [Db::MySql, Db::ClickHouse] {
        let options = Options {
            database: Some("audit".into()),
            ..Options::default()
        };
        let got: Vec<String> = with(db, "SELECT * FROM |", options)
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert!(got.contains(&"events".to_owned()), "{got:?}");
        assert!(got.contains(&"shop.customers".to_owned()), "{got:?}");
    }
}

#[test]
fn names_that_need_quoting_are_quoted_per_dialect() {
    for db in ALL {
        let mut s = schema(db);
        s.catalogs[0].schemas[0]
            .tables
            .push(table("order", &["id", "group", "two words text"]));
        let engine = Engine::new(Some(&s), db.dialect());
        let got = engine.complete(&marked("SELECT * FROM orde|")).suggestions;
        assert!(
            got.iter().any(|x| x.text == db.quoted("order")),
            "{db:?}: {got:?}"
        );
        let sql = format!("SELECT | FROM {}", db.quoted("order"));
        let got = engine.complete(&marked(&sql)).suggestions;
        for name in ["group", "two words"] {
            assert!(
                got.iter().any(|x| x.text == db.quoted(name)),
                "{db:?}: {got:?}"
            );
        }
    }
    // PostgreSQL and ClickHouse keep the case only of quoted names.
    offers(Db::Postgres, "SELECT * FROM orderL|", &["\"orderLog\""]);
    offers(Db::ClickHouse, "SELECT * FROM orderL|", &["`orderLog`"]);
    offers(Db::MySql, "SELECT * FROM orderL|", &["orderLog"]);
    offers(Db::Sqlite, "SELECT * FROM orderL|", &["orderLog"]);
}

#[test]
fn nothing_in_strings_comments_numbers_parameters() {
    for db in ALL {
        for sql in [
            "SELECT 'cu|",
            "SELECT '|' FROM customers",
            "SELECT 1 -- se|",
            "SELECT /* se| */ 1",
            "SELECT 12|",
            "SELECT :na|",
            "SELECT @na|",
        ] {
            assert!(texts(db, sql).is_empty(), "{db:?} {sql}");
        }
    }
    assert!(texts(Db::Postgres, "SELECT $$ sel| $$").is_empty());
    assert!(texts(Db::MySql, "SELECT 'it\\'s sel|'").is_empty());
    assert!(texts(Db::MySql, "SELECT 1 # se|").is_empty());
    // Inside a quoted name completion goes on.
    offers(Db::Postgres, "SELECT * FROM \"custom|", &["customers\""]);
    offers(Db::MySql, "SELECT * FROM `custom|`", &["customers"]);
}

#[test]
fn keywords_snippets_and_the_typed_case() {
    for db in ALL {
        offers(db, "SELECT * FROM customers wh|", &["where"]);
        offers(db, "SELECT * FROM customers WH|", &["WHERE"]);
        offers(db, "SELECT * FROM customers LEFT J|", &["JOIN"]);
        let snippets = |sql: &str| {
            with(
                db,
                sql,
                Options {
                    snippets: true,
                    ..Options::default()
                },
            )
        };
        for trigger in ["sel", "ins", "upd", "del", "cte"] {
            let got = snippets(&format!("{trigger}|"));
            let s = &got[0];
            assert_eq!(
                (s.kind, s.label.as_deref()),
                (SuggestionKind::Snippet, Some(trigger)),
                "{db:?}"
            );
            assert!(!s.placeholders.is_empty());
            for p in &s.placeholders {
                assert!(s.text.get(p.clone()).is_some_and(|t| !t.is_empty()));
            }
        }
        let s = &snippets("sel|")[0];
        assert_eq!(s.text, "select * from table_name");
        // The table is filled in first.
        assert_eq!(&s.text[s.placeholders[0].clone()], "table_name");
        assert_eq!(&s.text[s.placeholders[1].clone()], "*");
        // Only at the start of a statement, and only when asked for.
        assert!(
            snippets("SELECT sel|")
                .iter()
                .all(|s| s.kind != SuggestionKind::Snippet)
        );
        assert!(
            all_of(db, "sel|")
                .iter()
                .all(|s| s.kind != SuggestionKind::Snippet)
        );
    }
    assert!(
        with(
            Db::ClickHouse,
            "upd|",
            Options {
                snippets: true,
                ..Options::default()
            }
        )[0]
        .text
        .starts_with("alter table")
    );
}

#[test]
fn inside_a_statement_the_words_that_continue_it_come_first() {
    for db in ALL {
        let got = texts(db, "SELECT * FROM customers |");
        let at = |word: &str| got.iter().position(|t| t == word);
        assert!(at("WHERE") < at("ALTER TABLE"), "{db:?}: {got:?}");
        assert!(at("WHERE").is_some(), "{db:?}");
    }
}

#[test]
fn insert_offers_the_whole_column_list() {
    for db in ALL {
        for sql in ["INSERT INTO customers |", "INSERT INTO cust|"] {
            let got = all_of(db, sql);
            let s = got
                .iter()
                .find(|s| s.kind == SuggestionKind::Snippet)
                .unwrap_or_else(|| panic!("{db:?} {sql}: {got:?}"));
            assert!(
                s.text
                    .ends_with("(id, name, email) VALUES (id, name, email)"),
                "{}",
                s.text
            );
            let filled: Vec<&str> = s.placeholders.iter().map(|p| &s.text[p.clone()]).collect();
            assert_eq!(filled, ["id", "name", "email"]);
        }
        offers(
            db,
            "INSERT INTO customers (|",
            &["id, name, email) VALUES (id, name, email)"],
        );
        offers(db, "INSERT INTO customers (|)", &["id, name, email"]);
    }
}

#[test]
fn star_expands_to_the_columns() {
    for db in ALL {
        let expansion = |sql: &str| {
            all_of(db, sql)
                .into_iter()
                .find(|s| s.kind == SuggestionKind::Expand)
        };
        let s = expansion("SELECT *| FROM customers").expect("expansion");
        assert_eq!(s.text, "id, name, email");
        assert_eq!(s.range, 7..8);
        // Qualified when several tables are in view.
        let s = expansion("SELECT *| FROM customers c JOIN departments d ON 1=1").unwrap();
        assert_eq!(s.text, "c.id, c.name, c.email, d.id, d.name");
        let s = expansion("SELECT d.*| FROM customers c JOIN departments d ON 1=1").unwrap();
        assert_eq!((s.text.as_str(), s.range), ("d.id, d.name", 7..10));
        let s = expansion("WITH w AS (SELECT sku FROM products) SELECT *| FROM w").unwrap();
        assert_eq!(s.text, "sku");
        // Not for a multiplication, in `count(*)`, or for unknown tables.
        for sql in [
            "SELECT 2 *| FROM orders",
            "SELECT count(*|) FROM orders",
            "SELECT *| FROM nowhere",
        ] {
            assert!(expansion(sql).is_none(), "{db:?} {sql}");
        }
    }
}

#[test]
fn signatures_follow_the_argument() {
    let help = |db: Db, sql: &str| engine(db).signature_help(&marked(sql));
    for db in ALL {
        let h = help(db, "SELECT coalesce(a, |").expect("help");
        assert!(
            h.label.to_lowercase().starts_with("coalesce("),
            "{}",
            h.label
        );
        // A last parameter that repeats stays active.
        let h = help(db, "SELECT coalesce(a, b, c, d, |").unwrap();
        assert_eq!(h.active, Some(h.params.len() - 1));
        let h = help(db, "SELECT replace(name, 'a', |) FROM customers");
        assert_eq!(
            h.map(|h| h.active),
            (db != Db::ClickHouse).then_some(Some(2))
        );
        // A nested call, and back out of it.
        let h = help(db, "SELECT coalesce(upper(a|").unwrap();
        assert!(h.label.to_lowercase().starts_with("upper("));
        let h = help(db, "SELECT coalesce(upper(a), |").unwrap();
        assert_eq!(&h.label[..3].to_lowercase(), "coa");
        assert!(help(db, "SELECT coalesce(a)|").is_none());
        assert!(help(db, "SELECT * FROM t WHERE id IN (|").is_none());
        // The columns of an insert are the parameters of its rows.
        let h = help(
            db,
            "INSERT INTO customers (id, name) VALUES (1, 'a'), (2, |",
        )
        .unwrap();
        assert_eq!(&h.label[h.params[h.active.unwrap()].clone()], "name");
    }
}

#[test]
fn every_listed_function_has_a_signature() {
    for db in ALL {
        for f in db.dialect().functions {
            assert!(!f.returns.is_empty(), "{}", f.name);
            let h = engine(db).signature_help(&marked(&format!("SELECT {}(|", f.name)));
            assert!(h.is_some(), "{db:?} {}", f.name);
        }
    }
}
