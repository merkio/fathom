//! MySQL and MariaDB adapter: implements `DatabaseDriver` over `sqlx` (runtime queries only) and
//! `BackupEngine` with `mysqldump`/`mariadb-dump` and the `mysql`/`mariadb` client.
//!
//! One driver (kind `mysql`) serves both MySQL and MariaDB; the differences that matter (for
//! example `JSON` being an alias of `LONGTEXT` on MariaDB) are handled by the value mapping.
//!
//! Connection options: `sslmode` (`disable`, `prefer` (default), `require`, `verify-ca`,
//! `verify-full`), `sslrootcert` (CA file), `sslcert` and `sslkey` (client certificate).

mod backup;
mod dialect;
mod driver;
mod errors;
mod introspect;
mod session;
mod values;

pub use backup::MySqlBackup;
pub use driver::MySqlDriver;
