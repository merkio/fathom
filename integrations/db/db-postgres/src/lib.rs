//! PostgreSQL adapter: implements `DatabaseDriver` over `sqlx` (runtime queries only) and
//! `BackupEngine` with `pg_dump`, `pg_restore` and `psql`.

mod backup;
mod dialect;
mod driver;
mod errors;
mod introspect;
mod session;
mod values;

pub use backup::PostgresBackup;
pub use driver::PostgresDriver;
