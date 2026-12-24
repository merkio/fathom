//! Matching, ranking, aliases, joins and what is offered before the schema is there.

use sql_tools::SuggestionKind;

use super::*;

#[test]
fn matching_by_prefix_word_starts_and_subsequence() {
    for db in ALL {
        for typed in ["user_a", "usad", "ua", "urds", "addr"] {
            offers(db, &format!("SELECT * FROM {typed}|"), &["user_address"]);
        }
        offers(db, "SELECT * FROM oi|", &["order_items"]);
        offers(
            db,
            "SELECT * FROM ol|",
            &[&if matches!(db, Db::MySql | Db::Sqlite) {
                "orderLog".to_owned()
            } else {
                db.quoted("orderLog")
            }],
        );
        // Matched ranges, for highlighting.
        let s = &all_of(db, "SELECT * FROM usad|")[0];
        let matched: Vec<&str> = s.matches.iter().map(|r| &s.display()[r.clone()]).collect();
        assert_eq!(matched, ["us", "ad"]);
    }
}

#[test]
fn better_matches_come_first() {
    for db in ALL {
        let mut s = schema(db);
        let home = &mut s.catalogs[0].schemas[0].tables;
        // An exact short name among many longer and fuzzy ones.
        for i in 0..300 {
            home.push(table(&format!("tag_{i:03}"), &["id"]));
            home.push(table(&format!("t_alpha_g_{i:03}"), &["id"]));
        }
        home.push(table("tg", &["id"]));
        let engine = Engine::new(Some(&s), db.dialect());
        let got = engine.complete(&marked("SELECT * FROM tg|")).suggestions;
        assert_eq!(got[0].text, "tg", "{db:?}");
        assert!(got[0].exact);
        assert!(got.len() <= 100);
    }
    // Exact, then prefix, then word starts, then a subsequence.
    for db in ALL {
        let mut s = schema(db);
        s.catalogs[0].schemas[0].tables = ["cart", "car_x", "cab_and_rope", "chart", "car"]
            .iter()
            .map(|n| table(n, &["id"]))
            .collect();
        let engine = Engine::new(Some(&s), db.dialect());
        let got: Vec<String> = engine
            .complete(&marked("SELECT * FROM car|"))
            .suggestions
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert_eq!(
            got,
            ["car", "car_x", "cart", "cab_and_rope", "chart"],
            "{db:?}"
        );
    }
}

#[test]
fn recent_use_breaks_ties() {
    let mut engine = engine(Db::Postgres);
    engine.set_recent(&["select title from products".to_owned()]);
    let got = engine
        .complete(&marked("SELECT | FROM products"))
        .suggestions;
    assert_eq!(got[0].text, "title");
}

#[test]
fn table_suggestions_can_add_an_alias() {
    let aliases = Options {
        table_aliases: true,
        ..Options::default()
    };
    for db in ALL {
        let got = |sql: &str| -> Vec<String> {
            with(db, sql, aliases.clone())
                .into_iter()
                .map(|s| s.text)
                .collect()
        };
        assert_eq!(got("SELECT * FROM order_i|")[0], "order_items oi");
        assert_eq!(got("SELECT * FROM cust|")[0], "customers c");
        // Free of collisions.
        assert!(got("SELECT * FROM categories c, cust|").contains(&"customers c2".to_owned()));
        // And of keywords: `orders_needing` would be `on`.
        let mut s = schema(db);
        s.catalogs[0].schemas[0]
            .tables
            .push(table("orders_needing", &["id"]));
        let request = CompletionRequest {
            options: aliases.clone(),
            ..marked("SELECT * FROM orders_nee|")
        };
        let text = Engine::new(Some(&s), db.dialect())
            .complete(&request)
            .suggestions[0]
            .text
            .clone();
        assert_eq!(text, "orders_needing on2");
        // None where one is written already, or where it has no place.
        assert_eq!(got("SELECT * FROM cust| x")[0], "customers");
        assert_eq!(got("SELECT * FROM cust| AS x")[0], "customers");
        assert_eq!(got("INSERT INTO cust|")[0], "customers");
        assert_eq!(got("UPDATE cust|")[0], "customers");
        assert_eq!(got("DROP TABLE cust|")[0], "customers");
    }
}

#[test]
fn joins_come_with_their_condition() {
    let aliases = Options {
        table_aliases: true,
        ..Options::default()
    };
    for db in ALL {
        let got: Vec<String> = with(db, "SELECT * FROM orders o JOIN |", aliases.clone())
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert_eq!(got[0], "customers c ON o.customer_id = c.id", "{db:?}");
        assert!(got.contains(&"order_items oi ON oi.order_id = o.id".to_owned()));
        // A self join gets its own alias.
        let got: Vec<String> = with(db, "SELECT * FROM employees e JOIN emp|", aliases.clone())
            .into_iter()
            .map(|s| s.text)
            .collect();
        assert!(
            got.contains(&"employees e2 ON e2.manager_id = e.id".to_owned()),
            "{got:?}"
        );
        // Shared key names without a foreign key rank clearly lower.
        let got = all_of(db, "SELECT * FROM invoices JOIN |");
        let joined = got
            .iter()
            .position(|s| s.text == "orders ON invoices.customer_id = orders.customer_id")
            .unwrap_or_else(|| panic!("{db:?}: {got:?}"));
        assert_eq!(got[joined].detail.as_deref(), Some("same column name"));
        let last_table = got
            .iter()
            .rposition(|s| s.kind == SuggestionKind::Table)
            .unwrap();
        assert!(joined > last_table);
        // And in `ON`.
        offers(
            db,
            "SELECT * FROM invoices i JOIN orders o ON |",
            &["i.customer_id = o.customer_id"],
        );
    }
}

#[test]
fn columns_are_described() {
    for db in ALL {
        let got = all_of(db, "SELECT customer_i| FROM orders");
        assert_eq!(got[0].detail.as_deref(), Some("integer (orders)"));
        assert_eq!(got[0].doc.as_deref(), Some("references customers(id)"));
        let got = all_of(db, "SELECT i| FROM orders");
        assert_eq!(got[0].doc.as_deref(), Some("primary key, not null"));
    }
}

#[test]
fn before_the_schema_has_loaded() {
    for db in ALL {
        let loading = Engine::new(None, db.dialect());
        let get = |sql: &str| {
            let c = loading.complete(&marked(sql));
            assert!(c.schema_loading);
            c.suggestions
                .into_iter()
                .map(|s| s.text)
                .collect::<Vec<_>>()
        };
        assert!(get("sel|").contains(&"select".to_owned()));
        assert!(get("SELECT coa|").iter().any(|t| t == "coalesce("));
        // Names already in the statement.
        assert!(get("SELECT nam| FROM customers WHERE name = 1").contains(&"name".to_owned()));
        assert!(get("SELECT * FROM customers cust WHERE cus|").contains(&"cust".to_owned()));
        assert!(get("WITH w AS (SELECT 1 AS one) SELECT * FROM |").contains(&"w".to_owned()));
        assert!(get("WITH w AS (SELECT 1 AS one) SELECT on| FROM w").contains(&"one".to_owned()));
        assert!(!engine(db).complete(&marked("sel|")).schema_loading);
    }
}
