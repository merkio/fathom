//! Which tables, aliases and columns are visible where.

use super::*;

#[test]
fn subqueries_derived_tables_and_correlation() {
    for db in ALL {
        // Inside a subquery: its own columns first, the outer ones after them.
        let sql = "SELECT * FROM customers c WHERE EXISTS (SELECT 1 FROM orders o WHERE |)";
        let got = texts(db, sql);
        let inner = got.iter().position(|t| t == "total").expect("inner");
        let outer = got.iter().position(|t| t == "email").expect("outer");
        assert!(inner < outer, "{db:?}: {got:?}");
        // The inner tables are not visible outside.
        assert!(
            !columns(
                db,
                "SELECT | FROM customers WHERE id IN (SELECT customer_id FROM orders)"
            )
            .contains(&"total".to_owned()),
            "{db:?}"
        );
        // A derived table sees neither its siblings nor, without LATERAL, what precedes it.
        assert_eq!(
            columns(db, "SELECT * FROM customers c, (SELECT | FROM products) p"),
            ["id", "sku", "title"],
            "{db:?}"
        );
        // Its columns come from its select list.
        assert_eq!(
            columns(
                db,
                "SELECT | FROM (SELECT id AS key_id, name, total amount FROM customers, orders) d"
            ),
            ["amount", "key_id", "name"],
            "{db:?}"
        );
        assert_eq!(
            columns(db, "SELECT d.| FROM (SELECT * FROM products) d"),
            ["id", "sku", "title"],
            "{db:?}"
        );
        assert_eq!(
            columns(
                db,
                "SELECT d.| FROM (SELECT c.*, o.total FROM customers c JOIN orders o ON 1=1) d"
            ),
            ["email", "id", "name", "total"],
            "{db:?}"
        );
        // A column list after the alias renames them.
        assert_eq!(
            columns(
                db,
                "SELECT d.| FROM (SELECT id, name FROM customers) AS d (a, b)"
            ),
            ["a", "b"],
            "{db:?}"
        );
        // Nested twice.
        assert_eq!(
            columns(
                db,
                "SELECT x.| FROM (SELECT y.sku FROM (SELECT * FROM products) y) x"
            ),
            ["sku"],
            "{db:?}"
        );
    }
}

#[test]
fn lateral_subqueries_see_what_precedes_them() {
    for db in [Db::Postgres, Db::MySql] {
        let got = columns(
            db,
            "SELECT * FROM customers c JOIN LATERAL (SELECT total FROM orders o WHERE o.customer_id = c.|) x ON true",
        );
        assert_eq!(got, ["email", "id", "name"], "{db:?}");
    }
}

#[test]
fn each_arm_of_a_set_operation_has_its_own_tables() {
    for db in ALL {
        for op in ["UNION", "UNION ALL", "INTERSECT", "EXCEPT"] {
            let sql = format!("SELECT name FROM customers {op} SELECT | FROM products");
            assert_eq!(columns(db, &sql), ["id", "sku", "title"], "{db:?} {op}");
            let sql = format!("SELECT | FROM customers {op} SELECT sku FROM products");
            assert_eq!(columns(db, &sql), ["email", "id", "name"], "{db:?} {op}");
        }
        // ORDER BY after the last arm names the columns of the first.
        offers(
            db,
            "SELECT name AS label FROM customers UNION SELECT sku FROM products ORDER BY lab|",
            &["label"],
        );
    }
}

#[test]
fn common_table_expressions() {
    for db in ALL {
        let with = "WITH big AS (SELECT id, total AS amount FROM orders), named (a, b) AS (SELECT id, name FROM customers) ";
        offers(db, &format!("{with}SELECT * FROM |"), &["big", "named"]);
        assert_eq!(
            columns(db, &format!("{with}SELECT | FROM big")),
            ["amount", "id"],
            "{db:?}"
        );
        assert_eq!(
            columns(db, &format!("{with}SELECT n.| FROM named n")),
            ["a", "b"],
            "{db:?}"
        );
        // A later one sees the earlier ones; the earlier one not the later.
        offers(
            db,
            "WITH a AS (SELECT 1 AS x), b AS (SELECT * FROM |) SELECT 1",
            &["a"],
        );
        never(
            db,
            "WITH a AS (SELECT * FROM |), b AS (SELECT 1) SELECT 1",
            &["b"],
        );
        // Recursive: it sees itself, and takes its columns from the first arm.
        let recursive = "WITH RECURSIVE tree AS (SELECT id, manager_id FROM employees UNION ALL SELECT e.id, e.manager_id FROM employees e JOIN tree t ON e.manager_id = t.|) SELECT * FROM tree";
        assert_eq!(columns(db, recursive), ["id", "manager_id"], "{db:?}");
        // Only in the statement that declares it.
        never(
            db,
            "WITH gone AS (SELECT 1) SELECT 1; SELECT * FROM |",
            &["gone"],
        );
        // And in the subqueries of that statement.
        offers(
            db,
            "WITH seen AS (SELECT 1) SELECT * FROM customers WHERE id IN (SELECT * FROM |)",
            &["seen"],
        );
    }
    // Without RECURSIVE only SQLite lets one find itself.
    let sql = "WITH t AS (SELECT * FROM |) SELECT 1";
    never(Db::Postgres, sql, &["t"]);
    offers(Db::Sqlite, sql, &["t"]);
}
