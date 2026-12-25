//! What is marked, and above all what is not.

use sql_tools::{Diagnostic, DiagnosticKind};

use super::*;

fn diagnose(db: Db, sql: &str) -> Vec<Diagnostic> {
    // The cursor is far from the names under test unless the case marks it.
    let request = if sql.contains('|') {
        marked(sql)
    } else {
        CompletionRequest {
            // A line below the statement, so that no name ends at the cursor.
            sql: format!("{sql}\n"),
            cursor: sql.len() + 1,
            options: Options::default(),
        }
    };
    engine(db).diagnose(&request)
}

/// The marked names: (name, kind).
fn marks(db: Db, sql: &str) -> Vec<(String, DiagnosticKind)> {
    let plain = sql.replacen('|', "", 1);
    diagnose(db, sql)
        .into_iter()
        .map(|d| (plain[d.range].to_owned(), d.kind))
        .collect()
}

#[track_caller]
fn expect(db: Db, sql: &str, wanted: &[(&str, DiagnosticKind)]) {
    let wanted: Vec<(String, DiagnosticKind)> =
        wanted.iter().map(|(n, k)| ((*n).to_owned(), *k)).collect();
    assert_eq!(marks(db, sql), wanted, "{db:?} {sql}");
}

use DiagnosticKind::{
    AmbiguousColumn as Ambiguous, UnknownAlias as Alias, UnknownColumn as Column,
    UnknownTable as Table,
};

#[test]
fn unknown_tables_columns_and_aliases() {
    for db in ALL {
        expect(db, "SELECT * FROM custmers", &[("custmers", Table)]);
        expect(db, "SELECT nme FROM customers", &[("nme", Column)]);
        expect(db, "SELECT c.nme FROM customers c", &[("nme", Column)]);
        expect(db, "SELECT x.name FROM customers c", &[("x", Alias)]);
        // Once a table has an alias, its name no longer qualifies.
        expect(
            db,
            "SELECT customers.name FROM customers c",
            &[("customers", Alias)],
        );
        expect(
            db,
            "SELECT * FROM customers c WHERE c.id = 1 AND emial = 'a'",
            &[("emial", Column)],
        );
        expect(
            db,
            "SELECT * FROM customers ORDER BY nme",
            &[("nme", Column)],
        );
        expect(
            db,
            "SELECT count(*) FROM orders GROUP BY plcaed",
            &[("plcaed", Column)],
        );
        expect(
            db,
            "SELECT * FROM orders WHERE id IN (SELECT ordr_id FROM order_items)",
            &[("ordr_id", Column)],
        );
        expect(
            db,
            "WITH w AS (SELECT id FROM customers) SELECT name FROM w",
            &[("name", Column)],
        );
        expect(
            db,
            "SELECT d.email FROM (SELECT id, name FROM customers) d",
            &[("email", Column)],
        );
        expect(db, "UPDATE customers SET nme = 'x'", &[("nme", Column)]);
        expect(
            db,
            "UPDATE customers SET name = 'x' WHERE idd = 1",
            &[("idd", Column)],
        );
        expect(
            db,
            "INSERT INTO customers (id, nam) VALUES (1, 'a')",
            &[("nam", Column)],
        );
        expect(db, "DELETE FROM custmers WHERE 1=1", &[("custmers", Table)]);
        expect(db, "SELECT * FROM audit.event", &[("event", Table)]);
    }
}

#[test]
fn messages_suggest_close_names() {
    for db in ALL {
        let d = &diagnose(db, "SELECT emial FROM customers")[0];
        assert_eq!(d.message, "Unknown column `emial`");
        assert_eq!(d.suggestions, ["email"]);
        let d = &diagnose(db, "SELECT * FROM custmers")[0];
        assert_eq!(d.suggestions, ["customers"]);
        // It exists, but not where an unqualified name is looked up.
        let d = &diagnose(db, "SELECT * FROM events")[0];
        assert_eq!(d.suggestions, ["audit.events"], "{db:?}");
    }
}

#[test]
fn ambiguous_columns() {
    for db in [Db::Postgres, Db::MySql, Db::Sqlite] {
        expect(
            db,
            "SELECT id FROM orders o JOIN customers c ON o.customer_id = c.id",
            &[("id", Ambiguous)],
        );
        let d = diagnose(db, "SELECT name FROM customers, departments");
        assert_eq!(d[0].suggestions, ["customers.name", "departments.name"]);
    }
    for db in ALL {
        // USING merges the column, and ORDER BY can mean the selected one.
        expect(
            db,
            "SELECT customer_id FROM orders JOIN invoices USING (customer_id)",
            &[],
        );
        expect(
            db,
            "SELECT o.id FROM orders o JOIN customers c ON 1=1 ORDER BY id",
            &[],
        );
        // An outer table does not make an inner name ambiguous.
        expect(
            db,
            "SELECT * FROM customers WHERE EXISTS (SELECT id FROM orders)",
            &[],
        );
    }
    expect(
        Db::ClickHouse,
        "SELECT id FROM orders o JOIN customers c ON o.customer_id = c.id",
        &[],
    );
}

#[test]
fn silent_when_unsure() {
    for db in ALL {
        for sql in [
            // Tables made by the script, or elsewhere in the session.
            "CREATE TEMPORARY TABLE scratch (x int); SELECT y FROM scratch",
            "CREATE TABLE later (x int); SELECT * FROM later",
            "SELECT * INTO scratch FROM customers; SELECT z FROM scratch",
            "ALTER TABLE customers ADD COLUMN nick text; SELECT nick FROM customers",
            "USE audit; SELECT * FROM anything",
            "SET search_path TO audit; SELECT * FROM events",
            // Things this cannot know the columns of.
            "SELECT g FROM generate_series(1, 3) AS g",
            "SELECT whatever FROM some_function(1)",
            "SELECT x.anything FROM unknown_fn() x",
            "SELECT table_name FROM information_schema.tables",
            "SELECT anything FROM otherdb.sometable",
            "SELECT * FROM (SELECT 1 + 1 FROM customers) t WHERE t.x = 1",
            "SELECT nope FROM customers PIVOT (sum(id) FOR name IN ('a'))",
            // A second statement typed without `;`.
            "SELECT name FROM customers\nSELECT id FROM orders",
            "UPDATE orders SET total = 1\nSELECT id FROM customers",
            // Not a query.
            "ALTER TABLE nope DROP COLUMN x",
            "GRANT SELECT ON nope TO someone",
            // Unfinished.
            "SELECT nme FROM customers WHERE name = 'abc",
            "SELECT nme FROM customers WHERE (",
            "SELECT nme",
        ] {
            expect(db, sql, &[]);
        }
        // The name being typed.
        expect(db, "SELECT nam| FROM customers", &[]);
        expect(db, "SELECT * FROM custom|", &[]);
    }
    let mut request = marked("SELECT * FROM scratch|; ");
    request.sql = "SELECT * FROM scratch".into();
    request.options.known_tables = vec!["scratch".into()];
    request.cursor = 0;
    assert!(engine(Db::Postgres).diagnose(&request).is_empty());
    // While the schema loads nothing can be unknown.
    let loading = Engine::new(None, Db::Postgres.dialect());
    assert!(loading.diagnose(&marked("SELECT * FROM nope;|")).is_empty());
}

#[test]
fn only_the_statement_at_the_cursor() {
    for db in ALL {
        expect(
            db,
            "SELECT * FROM nope1; SELECT * FROM nope2|; SELECT 1",
            &[],
        );
        expect(
            db,
            "SELECT * FROM nope1; SELECT * FROM nope2 |; SELECT 1",
            &[("nope2", Table)],
        );
    }
}

/// Statements every dialect accepts.
const COMMON: &[&str] = &[
    "SELECT * FROM customers WHERE id = 1 OR name = 'x' ORDER BY 1",
    "WITH a AS (SELECT id FROM customers), b AS (SELECT * FROM a) SELECT b.id FROM b",
    "SELECT a.n FROM (SELECT count(*) AS n FROM orders) a",
    "SELECT CASE name WHEN 'x' THEN 1 END FROM customers",
    "SELECT EXISTS (SELECT 1 FROM orders) AS has_any",
    "INSERT INTO customers SELECT * FROM customers",
    "SELECT 1 AS a UNION SELECT 2 ORDER BY a",
    "SELECT * FROM orders o WHERE o.total > (SELECT avg(total) FROM orders)",
    "SELECT new.id FROM customers new",
    "SELECT * FROM (SELECT * FROM (SELECT id, name FROM customers) x) y WHERE name = id",
    "SELECT (total + 1) * 2 AS doubled FROM orders WHERE (id, total) IN ((1, 2))",
    "SELECT o.id FROM orders o INNER JOIN order_items i ON i.order_id = o.id AND i.qty > 1 INNER JOIN products p ON p.id = i.product_id",
    "SELECT * FROM customers",
    "SELECT c.id, c.name AS who, count(o.id) AS n FROM customers c LEFT JOIN orders o ON o.customer_id = c.id WHERE c.name LIKE 'a%' GROUP BY c.id, c.name HAVING count(o.id) > 1 ORDER BY n DESC LIMIT 10 OFFSET 5",
    "SELECT DISTINCT name FROM customers WHERE id IN (SELECT customer_id FROM orders WHERE total > 100)",
    "SELECT name, (SELECT max(total) FROM orders o WHERE o.customer_id = c.id) AS top FROM customers c",
    "SELECT CASE WHEN total > 10 THEN 'big' ELSE 'small' END AS size, total * 1.2 gross FROM orders ORDER BY size, gross",
    "SELECT * FROM orders WHERE placed BETWEEN '2024-01-01' AND '2024-12-31' AND total IS NOT NULL",
    "SELECT * FROM orders WHERE placed > CURRENT_DATE AND NOT EXISTS (SELECT 1 FROM invoices i WHERE i.customer_id = orders.customer_id)",
    "WITH big AS (SELECT customer_id, sum(total) AS spent FROM orders GROUP BY customer_id) SELECT c.name, b.spent FROM big b JOIN customers c ON c.id = b.customer_id ORDER BY b.spent DESC",
    "WITH RECURSIVE chain (id, boss, depth) AS (SELECT id, manager_id, 0 FROM employees WHERE manager_id IS NULL UNION ALL SELECT e.id, e.manager_id, c.depth + 1 FROM employees e JOIN chain c ON e.manager_id = c.id) SELECT * FROM chain ORDER BY depth",
    "SELECT name FROM customers UNION SELECT title FROM products ORDER BY name",
    "SELECT sum(total) OVER (PARTITION BY customer_id ORDER BY placed ROWS BETWEEN UNBOUNDED PRECEDING AND CURRENT ROW) FROM orders",
    "SELECT rank() OVER w FROM orders WINDOW w AS (ORDER BY total DESC)",
    "SELECT d.name, t.n FROM departments d JOIN (SELECT department_id, count(*) n FROM employees GROUP BY department_id) t ON t.department_id = d.id",
    "SELECT o.*, c.* FROM orders o, customers c WHERE o.customer_id = c.id",
    "SELECT products.title FROM products JOIN order_items USING (id)",
    "SELECT CAST(total AS char) AS t FROM orders",
    "INSERT INTO customers (id, name, email) VALUES (1, 'a', 'a@b.c'), (2, 'b', NULL)",
    "INSERT INTO invoices (id, customer_id, amount) SELECT id, customer_id, total FROM orders WHERE total > 0",
    "UPDATE orders SET total = total + 1, placed = CURRENT_TIMESTAMP WHERE id = 1",
    "DELETE FROM order_items WHERE order_id IN (SELECT id FROM orders WHERE placed < '2000-01-01')",
    "SELECT COUNT(*) total_rows, MIN(placed) first_one FROM orders",
    "SELECT * FROM customers AS c WHERE lower(c.email) = lower('X') -- trailing note\n",
    "/* head */ SELECT id, /* mid */ name FROM customers;",
    "SELECT recent_orders.total FROM recent_orders",
    "SELECT * FROM audit.events WHERE kind = 'x' ORDER BY created_at",
    "SELECT EXTRACT(YEAR FROM placed) AS y, count(*) FROM orders GROUP BY y",
    "SELECT substring(name FROM 1 FOR 2), trim(BOTH ' ' FROM email) FROM customers",
    "SELECT * FROM customers WHERE name IS NOT DISTINCT FROM email",
    "SELECT true AS yes, null AS nothing, -id AS negated FROM customers WHERE id % 2 = 0",
    "SELECT * FROM (orders o JOIN customers c ON c.id = o.customer_id) WHERE c.name = 'x'",
];

fn corpus(db: Db) -> &'static [&'static str] {
    match db {
        Db::Postgres => &[
            "SELECT * FROM (VALUES (1, 'a')) AS v (id, name) WHERE v.id = 1",
            "SELECT * FROM unnest(ARRAY[1]) WITH ORDINALITY AS t(v, n) WHERE t.n > 0",
            "SELECT * FROM customers TABLESAMPLE bernoulli(10)",
            r##"SELECT name AS "Full Name" FROM customers ORDER BY "Full Name", name COLLATE "C""##,
            "SELECT sum(total) FROM orders GROUP BY ROLLUP (customer_id)",
            "SELECT sum(total) FROM orders GROUP BY GROUPING SETS ((customer_id), ())",
            "SELECT * FROM orders FETCH FIRST 5 ROWS ONLY",
            "SELECT x FROM generate_series(1, 2) x",
            "SELECT 'a'::varchar(10), CAST(id AS character varying) FROM customers",
            "SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY total) FROM orders",
            "INSERT INTO customers (id) SELECT 1 WHERE NOT EXISTS (SELECT 1 FROM customers WHERE id = 1)",
            "WITH moved AS (DELETE FROM orders RETURNING *) INSERT INTO invoices (id) SELECT id FROM moved",
            "SELECT * FROM customers WHERE name = ANY($1::text[])",
            "UPDATE customers SET (name, email) = ('a', 'b') WHERE id = 1",
            "SELECT id::text, placed::timestamp with time zone, total::double precision FROM orders",
            "SELECT * FROM orders WHERE placed > now() - interval '7 days'",
            "SELECT date_trunc('month', placed) AS month, sum(total) FILTER (WHERE total > 0) FROM orders GROUP BY 1",
            "SELECT ctid, xmin, * FROM customers",
            "SELECT c FROM customers c",
            "SELECT row_to_json(c.*) FROM customers c",
            "SELECT * FROM customers c CROSS JOIN LATERAL (SELECT total FROM orders o WHERE o.customer_id = c.id ORDER BY placed DESC LIMIT 3) recent",
            "SELECT DISTINCT ON (customer_id) customer_id, total FROM orders ORDER BY customer_id, placed DESC NULLS LAST",
            "INSERT INTO customers (id, name) VALUES ($1, $2) ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name RETURNING id, name",
            "UPDATE orders AS o SET total = i.amount FROM invoices i WHERE i.customer_id = o.customer_id RETURNING o.id",
            "DELETE FROM order_items USING orders o WHERE o.id = order_items.order_id AND o.total = 0",
            "SELECT \"name\", \"public\".\"customers\".\"email\" FROM \"public\".\"customers\"",
            "SELECT string_agg(name, ', ' ORDER BY name) FROM customers",
            "SELECT * FROM pg_stat_activity WHERE state = 'active'",
            "SELECT $tag$ not a column $tag$ AS s, E'a\\n' FROM customers",
            "SELECT * FROM orders WHERE total = ANY(ARRAY[1, 2])",
            "SELECT * FROM customers WHERE email ~* 'x' AND name SIMILAR TO 'a%' FOR UPDATE SKIP LOCKED",
            "SELECT count(*), upper FROM (SELECT upper(name) FROM customers) u GROUP BY upper",
            "EXPLAIN ANALYZE SELECT * FROM customers WHERE id = 1",
            "SELECT EXTRACT(EPOCH FROM placed) FROM orders WHERE placed AT TIME ZONE 'UTC' > TIMESTAMP '2024-01-01'",
        ],
        Db::MySql => &[
            "SELECT * FROM customers LOCK IN SHARE MODE",
            "INSERT INTO customers SET name = 'x', email = 'y'",
            "REPLACE INTO customers (id) VALUES (1)",
            "SELECT IFNULL(total, 0) FROM orders ORDER BY FIELD(id, 3, 1)",
            "SELECT * FROM orders WHERE placed >= CURDATE() - INTERVAL 1 MONTH",
            "SELECT name, COUNT(*) FROM customers GROUP BY name WITH ROLLUP",
            "SELECT * FROM customers PARTITION (p0)",
            "SELECT BINARY name, _utf8mb4'x' FROM customers",
            "SELECT STRAIGHT_JOIN HIGH_PRIORITY name FROM customers",
            "SELECT `name`, shop.customers.email FROM `shop`.`customers`",
            "SELECT * FROM orders WHERE placed > DATE_SUB(NOW(), INTERVAL 7 DAY)",
            "SELECT TIMESTAMPDIFF(MONTH, placed, NOW()) AS age FROM orders",
            "SELECT DATE_FORMAT(placed, '%Y-%m') AS month, SUM(total) total FROM orders GROUP BY month HAVING total > 10",
            "INSERT INTO customers (id, name) VALUES (1, 'it\\'s') ON DUPLICATE KEY UPDATE name = VALUES(name)",
            "SELECT GROUP_CONCAT(name ORDER BY name SEPARATOR ', ') FROM customers # comment",
            "UPDATE orders o JOIN customers c ON c.id = o.customer_id SET o.total = 0 WHERE c.name = 'x'",
            "DELETE o FROM orders o LEFT JOIN customers c ON c.id = o.customer_id WHERE c.id IS NULL",
            "SELECT * FROM customers WHERE name REGEXP '^a' AND email = \"b\"",
            "SELECT SQL_CALC_FOUND_ROWS * FROM customers LIMIT 5, 10",
            "SELECT * FROM customers FORCE INDEX (PRIMARY) WHERE id = 1",
            "SELECT CAST(total AS DECIMAL(10, 2)), CONVERT(name USING utf8mb4) COLLATE utf8mb4_bin FROM customers, orders",
            "SELECT * FROM customers WHERE MATCH(name, email) AGAINST('x' IN BOOLEAN MODE)",
            "SELECT @row := @row + 1 AS n, name FROM customers",
            "SELECT IF(total > 0, 'a', 'b') FROM orders",
            "SELECT * FROM mysql.user",
        ],
        Db::Sqlite => &[
            "SELECT rowid, * FROM customers",
            "SELECT [name] FROM customers",
            "SELECT \"not a column\" FROM customers",
            "SELECT name AS n FROM customers WHERE n = 'x'",
            "SELECT strftime('%Y', placed), julianday('now') - julianday(placed) FROM orders",
            "INSERT OR REPLACE INTO customers (id, name) VALUES (?1, :name)",
            "INSERT INTO customers (id) VALUES (1) ON CONFLICT (id) DO NOTHING RETURNING *",
            "SELECT * FROM sqlite_master WHERE type = 'table'",
            "SELECT * FROM main.customers INDEXED BY idx WHERE id = 1",
            "SELECT * FROM customers WHERE name GLOB 'a*' COLLATE NOCASE",
            "SELECT json_extract(message, '$.a') FROM orderLog",
        ],
        Db::ClickHouse => &[
            "SELECT customer_id, sum(total) AS s FROM orders PREWHERE total > 0 WHERE s > 1 GROUP BY customer_id",
            "SELECT toStartOfMonth(placed) AS m, uniqExact(customer_id) FROM orders GROUP BY m ORDER BY m WITH FILL",
            "SELECT quantile(0.5)(total) FROM orders FINAL SAMPLE 0.1",
            "SELECT * EXCEPT (email) FROM customers",
            "SELECT arrayMap(x -> x + 1, [1, 2]) FROM customers",
            "SELECT name, tag FROM customers ARRAY JOIN splitByChar(',', email) AS tag",
            "SELECT * FROM system.parts WHERE active",
            "SELECT _part, id FROM orders",
            "SELECT * FROM orders WHERE customer_id GLOBAL IN (SELECT id FROM customers) SETTINGS max_threads = 1 FORMAT JSON",
            "SELECT * FROM orders ORDER BY total LIMIT 1 BY customer_id",
            "SELECT count() FROM orders WHERE placed > now() - INTERVAL 1 DAY",
            "WITH 10 AS lim SELECT total + lim FROM orders",
            "ALTER TABLE orders DELETE WHERE total = 0",
            "SELECT dateDiff('day', placed, today()) FROM orders",
            "SELECT o.total FROM orders o ANY LEFT JOIN customers c ON c.id = o.customer_id",
        ],
    }
}

#[test]
fn a_corpus_of_real_queries_is_clean() {
    let mut wrong = Vec::new();
    for db in ALL {
        for sql in COMMON.iter().chain(corpus(db)) {
            // The corpus names the schema MySQL and ClickHouse call `shop`.
            let found = diagnose(db, sql);
            if !found.is_empty() {
                wrong.push((db, *sql, marks(db, sql)));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
