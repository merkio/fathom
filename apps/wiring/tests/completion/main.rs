//! Table-driven tests of completion, signature help and diagnostics with the dialects the
//! adapters really declare. `|` marks the cursor in the SQL under test.
#![cfg(all(
    feature = "db-postgres",
    feature = "db-mysql",
    feature = "db-sqlite",
    feature = "db-clickhouse"
))]
#![allow(clippy::expect_used, clippy::unwrap_used)] // test helpers

mod diagnostics;
mod positions;
mod scopes;
mod suggestions;

use application::ports::DatabaseDriver;
use domain::{
    Catalog, Column, DataType, Dialect, ForeignKey, Schema, SchemaTree, Table, TableKind,
};
use sql_tools::{CompletionRequest, Engine, Options, Suggestion};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Db {
    Postgres,
    MySql,
    Sqlite,
    ClickHouse,
}

pub const ALL: [Db; 4] = [Db::Postgres, Db::MySql, Db::Sqlite, Db::ClickHouse];

impl Db {
    pub fn dialect(self) -> Dialect {
        match self {
            Db::Postgres => db_postgres::PostgresDriver::new().dialect(),
            Db::MySql => db_mysql::MySqlDriver::new().dialect(),
            Db::Sqlite => db_sqlite::SqliteDriver::new().dialect(),
            Db::ClickHouse => db_clickhouse::ClickHouseDriver::new().dialect(),
        }
    }

    /// The schema unqualified names are looked up in.
    pub fn home(self) -> &'static str {
        match self {
            Db::Postgres => "public",
            Db::Sqlite => "main",
            Db::MySql | Db::ClickHouse => "shop",
        }
    }

    pub fn quoted(self, name: &str) -> String {
        self.dialect().quote_identifier(name)
    }
}

fn column(spec: &str) -> Column {
    let (name, ty) = spec.rsplit_once(' ').unwrap_or((spec, "integer"));
    Column {
        name: name.into(),
        data_type: DataType::new(ty),
        nullable: name != "id",
        default: None,
    }
}

pub fn table(name: &str, columns: &[&str]) -> Table {
    let mut t = Table::new(name, TableKind::Table);
    t.columns = columns.iter().map(|c| column(c)).collect();
    if t.column("id").is_some() {
        t.primary_key = vec!["id".into()];
    }
    t
}

fn references(mut t: Table, column: &str, schema: &str, table: &str) -> Table {
    t.foreign_keys.push(ForeignKey {
        name: format!("fk_{column}"),
        columns: vec![column.into()],
        referenced_schema: Some(schema.into()),
        referenced_table: table.into(),
        referenced_columns: vec!["id".into()],
    });
    t
}

pub fn schema(db: Db) -> SchemaTree {
    let home = db.home();
    let orders = references(
        table(
            "orders",
            &["id", "customer_id", "total numeric", "placed date"],
        ),
        "customer_id",
        home,
        "customers",
    );
    let items = references(
        references(
            table("order_items", &["id", "order_id", "product_id", "qty"]),
            "order_id",
            home,
            "orders",
        ),
        "product_id",
        home,
        "products",
    );
    let employees = references(
        references(
            table(
                "employees",
                &["id", "manager_id", "department_id", "name text"],
            ),
            "manager_id",
            home,
            "employees",
        ),
        "department_id",
        home,
        "departments",
    );
    let mut recent = Table::new("recent_orders", TableKind::View);
    recent.columns = vec![column("id"), column("total numeric")];
    SchemaTree {
        search_path: vec![home.into()],
        catalogs: vec![Catalog {
            name: "app".into(),
            schemas: vec![
                Schema {
                    name: home.into(),
                    tables: vec![
                        table("customers", &["id", "name text", "email text"]),
                        orders,
                        items,
                        table("products", &["id", "sku text", "title text"]),
                        table(
                            "user_address",
                            &["id", "user_id", "street text", "city text"],
                        ),
                        table("invoices", &["id", "customer_id", "amount numeric"]),
                        table("orderLog", &["id", "message text"]),
                        employees,
                        table("departments", &["id", "name text"]),
                        recent,
                    ],
                },
                Schema {
                    name: "audit".into(),
                    tables: vec![table(
                        "events",
                        &["id", "kind text", "created_at timestamp"],
                    )],
                },
            ],
        }],
    }
}

pub fn engine(db: Db) -> Engine {
    Engine::new(Some(&schema(db)), db.dialect())
}

/// The SQL and cursor of a marked text.
pub fn marked(marked: &str) -> CompletionRequest {
    let cursor = marked.find('|').expect("cursor marker");
    CompletionRequest {
        sql: marked.replacen('|', "", 1),
        cursor,
        options: Options::default(),
    }
}

pub fn all_of(db: Db, sql: &str) -> Vec<Suggestion> {
    engine(db).complete(&marked(sql)).suggestions
}

pub fn with(db: Db, sql: &str, options: Options) -> Vec<Suggestion> {
    let request = CompletionRequest {
        options,
        ..marked(sql)
    };
    engine(db).complete(&request).suggestions
}

pub fn texts(db: Db, sql: &str) -> Vec<String> {
    all_of(db, sql).into_iter().map(|s| s.text).collect()
}

/// The column names offered, without qualifiers, sorted and each once.
pub fn columns(db: Db, sql: &str) -> Vec<String> {
    let mut out: Vec<String> = all_of(db, sql)
        .into_iter()
        .filter(|s| s.kind == sql_tools::SuggestionKind::Column)
        .map(|s| s.text.rsplit('.').next().unwrap_or_default().to_owned())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Every text in `wanted` is offered.
#[track_caller]
pub fn offers(db: Db, sql: &str, wanted: &[&str]) {
    let got = texts(db, sql);
    for w in wanted {
        assert!(
            got.iter().any(|t| t == w),
            "{db:?} {sql}: no {w} in {got:?}"
        );
    }
}

#[track_caller]
pub fn never(db: Db, sql: &str, unwanted: &[&str]) {
    let got = texts(db, sql);
    for w in unwanted {
        assert!(!got.iter().any(|t| t == w), "{db:?} {sql}: {w} in {got:?}");
    }
}

#[track_caller]
pub fn first(db: Db, sql: &str, wanted: &str) {
    let got = texts(db, sql);
    assert_eq!(
        got.first().map(String::as_str),
        Some(wanted),
        "{db:?} {sql}: {got:?}"
    );
}
