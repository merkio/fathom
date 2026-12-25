//! The optional configuration file (`fathom.toml` in the data directory, or the path in
//! `FATHOM_CONFIG`): declared connections, which export adapters are enabled and which
//! destinations exist.
//!
//! Credentials never have to be written in the file: any value can be `{ env = "NAME" }` (read
//! from an environment variable) or `{ file = "/path" }` (read from a file, for example a
//! Docker or Kubernetes secret). A literal secret in the file also works, so protect the file.
//!
//! Parsing is pure (the environment is passed in) so it is fully testable. A broken destination
//! is reported and skipped; it never stops the application from starting.

use std::collections::BTreeMap;
use std::path::Path;

use application::declared::DeclaredConnection;
use application::policy::Policy;
use application::ports::{FileStorageConfig, FileStorageFactory, ToolCommand, Tools};
use application::registry::DestinationRegistry;
use domain::{ConnectionId, ConnectionProfile, DriverKind};
use secrecy::SecretString;
use uuid::Uuid;

/// The tools `[backup.tools]` may set.
const BACKUP_TOOLS: &[&str] = &[
    "pg_dump",
    "pg_restore",
    "psql",
    "mysqldump",
    "mysql",
    "mariadb_dump",
    "mariadb",
];

/// Setting names whose values are secrets: kept out of logs and out of the UI.
const SECRET_KEYS: &[&str] = &[
    "access_key_id",
    "secret_access_key",
    "session_token",
    "password",
    "token",
];

/// What a `[[connection]]` may say. Anything else is a mistake, and the connection is left out:
/// a misspelt `read_only` must not leave it writable.
const CONNECTION_KEYS: &[&str] = &[
    "id",
    "name",
    "driver",
    "host",
    "port",
    "user",
    "password",
    "database",
    "read_only",
    "options",
];

/// Ids of declared connections are derived from their names within this namespace, so that
/// tabs, history and saved queries find them again after a restart.
const CONNECTION_NAMESPACE: Uuid = Uuid::from_u128(0x6f1a_2b7c_93d4_4e0a_9c55_1d8e_77aa_3b21);

/// Settings that are folder paths (a leading `~` means the home directory).
const PATH_KEYS: &[&str] = &["path", "mount_path"];

#[derive(Debug, Default)]
pub struct Config {
    /// Adapter kinds that may be used. Default: only `local`.
    pub enabled: Vec<String>,
    pub max_export_rows: Option<u32>,
    pub destinations: Vec<FileStorageConfig>,
    /// The `[keys]` table: action id → key combinations (an empty list unbinds the action).
    pub keys: std::collections::BTreeMap<String, Vec<String>>,
    /// The `[[connection]]` tables.
    pub connections: Vec<DeclaredConnection>,
    /// Things wrong with connections (those are left out).
    pub connection_problems: Vec<String>,
    /// The `[backup.tools]` table. Only this file can set them: a tool is a program that runs.
    pub tools: Tools,
    /// Things wrong with individual entries (those entries are skipped).
    pub problems: Vec<String>,
}

pub type EnvLookup<'a> = &'a dyn Fn(&str) -> Option<String>;

fn scalar_text(v: &toml::Value) -> Option<String> {
    match v {
        toml::Value::String(s) => Some(s.clone()),
        toml::Value::Integer(i) => Some(i.to_string()),
        toml::Value::Boolean(b) => Some(b.to_string()),
        _ => None,
    }
}

/// A value: a literal, `{ env = "NAME" }` or `{ file = "path" }`. The error never contains the
/// value, only where it was supposed to come from.
fn resolve_value(
    key: &str,
    v: &toml::Value,
    env: EnvLookup<'_>,
    read_file: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    if let Some(table) = v.as_table() {
        return match (table.get("env"), table.get("file")) {
            (Some(name), None) => {
                let name = name
                    .as_str()
                    .ok_or_else(|| format!("`{key}`: `env` must be a variable name"))?;
                env(name)
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("`{key}`: the environment variable `{name}` is not set"))
            }
            (None, Some(path)) => {
                let path = path
                    .as_str()
                    .ok_or_else(|| format!("`{key}`: `file` must be a path"))?;
                read_file(path)
                    .map(|s| s.trim().to_owned())
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| format!("`{key}`: could not read `{path}`"))
            }
            _ => Err(format!(
                "`{key}`: use a value, `{{ env = \"NAME\" }}` or `{{ file = \"path\" }}`"
            )),
        };
    }
    scalar_text(v).ok_or_else(|| format!("`{key}`: expected a string, number or boolean"))
}

fn expand_home(value: &str, home: Option<&Path>) -> String {
    match (value.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest).display().to_string(),
        _ if value == "~" => home.map_or_else(|| value.to_owned(), |h| h.display().to_string()),
        _ => value.to_owned(),
    }
}

fn parse_destination(
    entry: &toml::Table,
    env: EnvLookup<'_>,
    read_file: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Result<FileStorageConfig, String> {
    let name = entry
        .get("name")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or("a destination has no `name`")?
        .to_owned();
    let kind = entry
        .get("kind")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|k| !k.is_empty())
        .ok_or_else(|| format!("`{name}` has no `kind`"))?
        .to_owned();
    let mut settings = BTreeMap::new();
    let mut secrets = BTreeMap::new();
    for (key, value) in entry {
        if key == "name" || key == "kind" {
            continue;
        }
        let text =
            resolve_value(key, value, env, read_file).map_err(|e| format!("`{name}`: {e}"))?;
        if SECRET_KEYS.contains(&key.as_str()) {
            secrets.insert(key.clone(), SecretString::from(text));
        } else if PATH_KEYS.contains(&key.as_str()) {
            settings.insert(key.clone(), expand_home(&text, home));
        } else {
            settings.insert(key.clone(), text);
        }
    }
    Ok(FileStorageConfig {
        name,
        kind,
        settings,
        secrets,
    })
}

fn parse_connection(
    entry: &toml::Table,
    env: EnvLookup<'_>,
    read_file: &dyn Fn(&str) -> Option<String>,
) -> Result<DeclaredConnection, String> {
    let text = |key: &str| -> Result<Option<String>, String> {
        match entry.get(key) {
            None => Ok(None),
            Some(v) => resolve_value(key, v, env, read_file).map(Some),
        }
    };
    let name = entry
        .get("name")
        .and_then(toml::Value::as_str)
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .ok_or("a connection has no `name`")?;
    let named = |e: String| format!("`{name}`: {e}");
    if let Some(unknown) = entry
        .keys()
        .find(|k| !CONNECTION_KEYS.contains(&k.as_str()))
    {
        return Err(named(format!(
            "`{unknown}` is not a setting of a connection (use {})",
            CONNECTION_KEYS.join(", ")
        )));
    }
    let driver = text("driver")
        .map_err(named)?
        .map(|d| d.trim().to_lowercase())
        .filter(|d| !d.is_empty())
        .ok_or_else(|| named("`driver` is missing".into()))?;
    let host = match text("host").map_err(named)? {
        Some(host) if !host.trim().is_empty() => host.trim().to_owned(),
        // A SQLite database is a file: there is no host to name.
        _ if driver == "sqlite" => "localhost".into(),
        _ => return Err(named("`host` is missing".into())),
    };
    let mut profile = ConnectionProfile::new(name, DriverKind::new(driver), host);
    profile.id = ConnectionId(match entry.get("id") {
        None => Uuid::new_v5(&CONNECTION_NAMESPACE, name.as_bytes()),
        Some(id) => id
            .as_str()
            .and_then(|id| Uuid::parse_str(id).ok())
            .ok_or_else(|| named("`id` must be a UUID".into()))?,
    });
    profile.port = match text("port").map_err(named)? {
        None => None,
        Some(port) => Some(
            port.trim()
                .parse()
                .map_err(|_| named("`port` must be a number from 0 to 65535".into()))?,
        ),
    };
    profile.username = text("user").map_err(named)?.unwrap_or_default();
    profile.database = text("database").map_err(named)?.filter(|d| !d.is_empty());
    if let Some(options) = entry.get("options") {
        let table = options.as_table().ok_or_else(|| {
            named("`options` must be a table such as { sslmode = \"require\" }".into())
        })?;
        for (key, value) in table {
            if matches!(key.as_str(), "read_only" | "declared") {
                return Err(named(format!("`{key}` does not belong in `options`")));
            }
            let value = scalar_text(value)
                .ok_or_else(|| named(format!("`options.{key}` must be a single value")))?;
            profile.options.insert(key.clone(), value);
        }
    }
    if let Some(read_only) = entry.get("read_only") {
        profile.set_read_only(
            read_only
                .as_bool()
                .ok_or_else(|| named("`read_only` must be true or false".into()))?,
        );
    }
    Ok(DeclaredConnection {
        password: text("password").map_err(named)?.map(SecretString::from),
        profile,
    })
}

fn parse_connections(
    root: &toml::Table,
    env: EnvLookup<'_>,
    read_file: &dyn Fn(&str) -> Option<String>,
    config: &mut Config,
) {
    let Some(entries) = root.get("connection") else {
        return;
    };
    let not_tables = "write each connection as a `[[connection]]` table";
    let Some(entries) = entries.as_array() else {
        config.connection_problems.push(not_tables.into());
        return;
    };
    for entry in entries {
        let Some(table) = entry.as_table() else {
            config.connection_problems.push(not_tables.into());
            continue;
        };
        match parse_connection(table, env, read_file) {
            Ok(c) => {
                if config
                    .connections
                    .iter()
                    .any(|other| other.profile.name == c.profile.name)
                {
                    config
                        .connection_problems
                        .push(format!("two connections are named `{}`", c.profile.name));
                } else {
                    config.connections.push(c);
                }
            }
            Err(e) => config.connection_problems.push(e),
        }
    }
}

/// Where a syntax error is and what it is, without the line it is on: that line may hold a
/// password.
fn syntax_error(text: &str, e: &toml::de::Error) -> String {
    let line = e
        .span()
        .and_then(|span| text.get(..span.start))
        .map(|before| before.matches('\n').count() + 1);
    let at = line.map_or_else(String::new, |line| format!(" at line {line}"));
    format!(
        "the configuration file is not valid TOML{at}: {}",
        e.message()
    )
}

/// Reads the configuration text. `Err` only for a syntax error in the file itself.
pub fn parse(
    text: &str,
    env: EnvLookup<'_>,
    read_file: &dyn Fn(&str) -> Option<String>,
    home: Option<&Path>,
) -> Result<Config, String> {
    let root: toml::Table = text
        .parse()
        .map_err(|e: toml::de::Error| syntax_error(text, &e))?;
    let mut config = Config {
        enabled: default_enabled(),
        ..Config::default()
    };
    let export = root.get("export").and_then(toml::Value::as_table);
    if let Some(export) = export {
        if let Some(list) = export.get("enabled") {
            match list.as_array() {
                Some(items) => {
                    config.enabled = items
                        .iter()
                        .filter_map(|v| v.as_str().map(|s| s.trim().to_lowercase()))
                        .collect();
                }
                None => config
                    .problems
                    .push("`export.enabled` must be a list such as [\"local\", \"s3\"]".into()),
            }
        }
        if let Some(rows) = export.get("max_rows") {
            match rows
                .as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n > 0)
            {
                Some(n) => config.max_export_rows = Some(n),
                None => config
                    .problems
                    .push("`export.max_rows` must be a positive whole number".into()),
            }
        }
        if let Some(entries) = export.get("destination").and_then(toml::Value::as_array) {
            for entry in entries {
                let Some(table) = entry.as_table() else {
                    config
                        .problems
                        .push("each `[[export.destination]]` must be a table".into());
                    continue;
                };
                match parse_destination(table, env, read_file, home) {
                    Ok(d) => {
                        if config.destinations.iter().any(|x| x.name == d.name) {
                            config
                                .problems
                                .push(format!("two destinations are named `{}`", d.name));
                        } else {
                            config.destinations.push(d);
                        }
                    }
                    Err(e) => config.problems.push(e),
                }
            }
        }
    }
    parse_connections(&root, env, read_file, &mut config);
    if let Some(tools) = root.get("backup").and_then(|b| b.get("tools")) {
        parse_tools(tools, home, &mut config);
    }
    if let Some(keys) = root.get("keys") {
        match keys.as_table() {
            Some(table) => {
                for (action, value) in table {
                    match parse_key_list(value) {
                        Some(list) => {
                            config.keys.insert(action.clone(), list);
                        }
                        None => config.problems.push(format!(
                            "keys.{action} must be a key combination such as \"Ctrl+S\", a list of them, or \"none\""
                        )),
                    }
                }
            }
            None => config
                .problems
                .push("`keys` must be a table: [keys]".into()),
        }
    }
    Ok(config)
}

/// Each tool is a path (or a name on `PATH`), or a command as a list of words.
fn parse_tools(tools: &toml::Value, home: Option<&Path>, config: &mut Config) {
    let Some(table) = tools.as_table() else {
        config
            .problems
            .push("`backup.tools` must be a table: [backup.tools]".into());
        return;
    };
    for (name, value) in table {
        if !BACKUP_TOOLS.contains(&name.as_str()) {
            config.problems.push(format!(
                "backup.tools.{name} is not a tool Fathom runs (use {})",
                BACKUP_TOOLS.join(", ")
            ));
            continue;
        }
        let words = match value {
            // One word, so a path with spaces stays one.
            toml::Value::String(s) => Some(vec![expand_home(s, home)]),
            toml::Value::Array(items) => items
                .iter()
                .map(|i| i.as_str().map(str::to_owned))
                .collect(),
            _ => None,
        };
        match words.and_then(ToolCommand::from_words) {
            Some(command) => {
                config.tools.0.insert(name.clone(), command);
            }
            None => config.problems.push(format!(
                "backup.tools.{name} must be a path or a command such as [\"podman\", \"run\", ...]"
            )),
        }
    }
}

fn parse_key_list(value: &toml::Value) -> Option<Vec<String>> {
    match value {
        toml::Value::String(s) => Some(vec![s.clone()]),
        toml::Value::Array(items) => items
            .iter()
            .map(|i| i.as_str().map(str::to_owned))
            .collect(),
        _ => None,
    }
}

/// Every built-in adapter kind: the default when the configuration does not say otherwise.
pub fn default_enabled() -> Vec<String> {
    ["local", "s3", "smb", "nfs"].map(str::to_owned).into()
}

/// Builds the registry: only enabled kinds, through their factories. `default_local` is used
/// when nothing usable was configured, so exporting always has somewhere to go.
pub fn build_registry(
    config: &Config,
    factories: &[Box<dyn FileStorageFactory>],
    default_local: &Path,
) -> DestinationRegistry {
    build_registry_under(Policy::Desktop, config, factories, default_local)
}

/// [`build_registry`] under the rules of the machine: what they refuse is explained, and there
/// is no default local folder where local folders are refused.
pub fn build_registry_under(
    policy: Policy,
    config: &Config,
    factories: &[Box<dyn FileStorageFactory>],
    default_local: &Path,
) -> DestinationRegistry {
    let mut registry = DestinationRegistry::new();
    for problem in &config.problems {
        registry.report_problem(problem.clone());
    }
    for d in &config.destinations {
        if !config.enabled.contains(&d.kind) {
            registry.report_problem(format!(
                "`{}` uses the `{}` adapter, which is not enabled. Add it to `enabled` under [export].",
                d.name, d.kind
            ));
            continue;
        }
        if let Err(why) = policy.declared_storage(&d.kind) {
            registry.report_problem(format!("`{}`: {why}", d.name));
            continue;
        }
        let Some(factory) = factories.iter().find(|f| f.kind() == d.kind) else {
            registry.report_problem(format!(
                "`{}`: this build has no `{}` adapter.",
                d.name, d.kind
            ));
            continue;
        };
        match factory.create(d) {
            Ok(destination) => registry.register(d.name.clone(), destination),
            Err(e) => registry.report_problem(e.to_string()),
        }
    }
    if registry.list().is_empty()
        && policy.declared_storage("local").is_ok()
        && let Some(factory) = factories.iter().find(|f| f.kind() == "local")
    {
        let mut settings = BTreeMap::new();
        settings.insert("path".to_owned(), default_local.display().to_string());
        let fallback = FileStorageConfig {
            name: "Local exports".into(),
            kind: "local".into(),
            settings,
            secrets: BTreeMap::new(),
        };
        if let Ok(destination) = factory.create(&fallback) {
            registry.register(fallback.name, destination);
        }
    }
    registry
}

#[cfg(test)]
mod tests {
    use secrecy::ExposeSecret;

    use super::*;

    fn env(vars: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            vars.iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    fn no_files(_: &str) -> Option<String> {
        None
    }

    fn parse_with(text: &str, vars: &'static [(&'static str, &'static str)]) -> Config {
        parse(text, &env(vars), &no_files, Some(Path::new("/home/u"))).expect("valid toml")
    }

    const SAMPLE: &str = r#"
[export]
enabled = ["local", "s3"]
max_rows = 5000

[[export.destination]]
name = "Analytics archive"
kind = "s3"
bucket = "acme-analytics"
prefix = "exports/"
access_key_id = { env = "KEY_ID" }
secret_access_key = { env = "KEY_SECRET" }

[[export.destination]]
name = "Local exports"
kind = "local"
path = "~/fathom-exports"
"#;

    #[test]
    fn backup_tools_are_a_path_or_a_command() {
        let config = parse_with(
            r#"
[backup.tools]
pg_dump = ["podman", "run", "--rm", "-i", "docker.io/library/postgres:18", "pg_dump"]
psql = "~/pg tools/psql"
mysql = []
rm = "/bin/rm"
"#,
            &[],
        );
        let dump = config.tools.command("pg_dump", "pg_dump");
        assert_eq!(dump.program, "podman");
        assert_eq!(dump.args.last().map(String::as_str), Some("pg_dump"));
        let psql = config.tools.command("psql", "psql");
        assert_eq!(psql.program, "/home/u/pg tools/psql");
        assert!(psql.args.is_empty());
        assert!(!config.tools.is_configured("mysql"));
        assert!(!config.tools.is_configured("rm"));
        assert_eq!(config.problems.len(), 2, "{:?}", config.problems);
    }

    #[test]
    fn a_full_file_is_read_with_env_indirection_and_home_expansion() {
        let c = parse_with(SAMPLE, &[("KEY_ID", "AKIA123"), ("KEY_SECRET", "s3cr3t")]);
        assert!(c.problems.is_empty(), "{:?}", c.problems);
        assert_eq!(c.enabled, ["local", "s3"]);
        assert_eq!(c.max_export_rows, Some(5000));
        let s3 = &c.destinations[0];
        assert_eq!(s3.settings["bucket"], "acme-analytics");
        assert_eq!(s3.secrets["access_key_id"].expose_secret(), "AKIA123");
        assert!(
            !s3.settings.contains_key("access_key_id"),
            "secrets stay out of settings"
        );
        assert_eq!(c.destinations[1].settings["path"], "/home/u/fathom-exports");
    }

    #[test]
    fn a_missing_variable_skips_the_destination_and_names_the_variable_not_a_value() {
        let c = parse_with(SAMPLE, &[("KEY_ID", "AKIA123")]);
        assert_eq!(c.destinations.len(), 1, "only the local one survives");
        assert!(c.problems[0].contains("KEY_SECRET"), "{:?}", c.problems);
        assert!(!c.problems[0].contains("AKIA123"));
    }

    #[test]
    fn values_can_come_from_files_and_literals() {
        let read = |p: &str| (p == "/run/secrets/pw").then(|| "from-file\n".to_owned());
        let text = r#"
[[export.destination]]
name = "Share"
kind = "smb"
mount_path = "/mnt/team"
password = { file = "/run/secrets/pw" }
token = "literal"
"#;
        let c = parse(text, &env(&[]), &read, None).unwrap();
        let d = &c.destinations[0];
        assert_eq!(d.secrets["password"].expose_secret(), "from-file");
        assert_eq!(d.secrets["token"].expose_secret(), "literal");
        assert!(c.problems.is_empty());
    }

    #[test]
    fn bad_entries_are_reported_and_do_not_stop_the_good_ones() {
        let text = r#"
[[export.destination]]
kind = "local"

[[export.destination]]
name = "No kind"

[[export.destination]]
name = "Weird"
kind = "s3"
bucket = ["not", "a", "scalar"]

[[export.destination]]
name = "Fine"
kind = "local"
path = "/tmp/x"

[[export.destination]]
name = "Fine"
kind = "local"
path = "/tmp/y"
"#;
        let c = parse_with(text, &[]);
        assert_eq!(c.destinations.len(), 1);
        assert_eq!(c.problems.len(), 4, "{:?}", c.problems);
    }

    #[test]
    fn invalid_toml_is_an_error_for_the_caller_to_report() {
        assert!(parse("[export", &env(&[]), &no_files, None).is_err());
    }

    #[test]
    fn the_keys_table_accepts_a_string_or_a_list_and_reports_other_types() {
        let c = parse_with(
            "[keys]\nrun_query = \"Ctrl+R\"\nsave_query = [\"Ctrl+S\", \"F2\"]\nexport_data = []\nfocus_mode = 5",
            &[],
        );
        assert_eq!(c.keys["run_query"], ["Ctrl+R"]);
        assert_eq!(c.keys["save_query"], ["Ctrl+S", "F2"]);
        assert!(c.keys["export_data"].is_empty());
        assert!(!c.keys.contains_key("focus_mode"));
        assert_eq!(c.problems.len(), 1);
        assert!(c.problems[0].contains("keys.focus_mode"));
    }

    #[test]
    fn defaults_enable_every_adapter_and_reject_nonsense_limits() {
        let c = parse_with("", &[]);
        assert_eq!(c.enabled, ["local", "s3", "smb", "nfs"]);
        let c = parse_with("[export]\nmax_rows = 0\nenabled = \"s3\"", &[]);
        assert_eq!(c.problems.len(), 2);
    }

    // ---- building the registry ---------------------------------------------------------------

    fn factories() -> Vec<Box<dyn FileStorageFactory>> {
        vec![
            Box::new(export_local::FolderFactory::local()),
            Box::new(export_local::FolderFactory::smb()),
            Box::new(export_s3::S3Factory),
        ]
    }

    #[test]
    fn only_enabled_adapters_are_built_and_the_rest_are_explained() {
        let text = r#"
[export]
enabled = ["local"]

[[export.destination]]
name = "Archive"
kind = "s3"
bucket = "b"

[[export.destination]]
name = "Mine"
kind = "local"
path = "/tmp/mine"
"#;
        let registry = build_registry(&parse_with(text, &[]), &factories(), Path::new("/d"));
        let names: Vec<_> = registry.list().into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["Mine"]);
        assert!(
            registry
                .problems()
                .iter()
                .any(|p| p.contains("not enabled")),
            "{:?}",
            registry.problems()
        );
    }

    #[test]
    fn an_adapter_the_build_does_not_have_is_reported() {
        let text = "[export]\nenabled = [\"local\", \"nfs\"]\n[[export.destination]]\nname = \"N\"\nkind = \"nfs\"\npath = \"/mnt\"";
        let registry = build_registry(&parse_with(text, &[]), &factories(), Path::new("/d"));
        assert!(
            registry
                .problems()
                .iter()
                .any(|p| p.contains("no `nfs` adapter"))
        );
    }

    #[test]
    fn with_nothing_configured_exports_still_have_a_local_folder() {
        let registry = build_registry(
            &parse_with("", &[]),
            &factories(),
            Path::new("/data/exports"),
        );
        let list = registry.list();
        assert_eq!(list.len(), 1);
        assert_eq!(
            (list[0].name.as_str(), list[0].kind.as_str()),
            ("Local exports", "local")
        );
        assert_eq!(list[0].location, "/data/exports");
    }

    #[test]
    fn a_destination_that_fails_validation_is_reported_not_fatal() {
        let text = "[export]\nenabled = [\"local\", \"s3\"]\n[[export.destination]]\nname = \"NoBucket\"\nkind = \"s3\"";
        let registry = build_registry(&parse_with(text, &[]), &factories(), Path::new("/d"));
        assert!(registry.problems().iter().any(|p| p.contains("bucket")));
        assert_eq!(
            registry.list().len(),
            1,
            "falls back to the default local folder"
        );
    }

    #[test]
    fn the_shipped_example_file_is_valid_and_builds() {
        let example = include_str!("../../../fathom.example.toml");
        let config = parse_with(example, &[]);
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        assert_eq!(config.enabled, ["local", "s3", "smb", "nfs"]);
        assert_eq!(config.max_export_rows, None, "no cap by default");
        let registry = build_registry(&config, &factories_all(), Path::new("/d"));
        let names: Vec<_> = registry.list().into_iter().map(|d| d.name).collect();
        assert_eq!(names, ["Local exports", "Analytics archive"]);
        assert!(registry.problems().is_empty(), "{:?}", registry.problems());
    }

    #[test]
    fn every_commented_example_destination_is_valid_when_uncommented() {
        // Uncomment the optional blocks (lines that start with `# ` followed by TOML) and check
        // that the result still parses and every destination builds.
        let example = include_str!("../../../fathom.example.toml");
        let mut lines = Vec::new();
        let mut in_block = false;
        for line in example.lines() {
            if line.starts_with("# [[export.destination]]") {
                in_block = true;
            }
            if in_block {
                if let Some(rest) = line.strip_prefix("# ") {
                    lines.push(rest.to_owned());
                    continue;
                }
                in_block = false;
            }
            lines.push(line.to_owned());
        }
        let config = parse_with(
            &lines.join("\n"),
            &[("MINIO_ACCESS_KEY", "a"), ("MINIO_SECRET_KEY", "b")],
        );
        assert!(config.problems.is_empty(), "{:?}", config.problems);
        let registry = build_registry(&config, &factories_all(), Path::new("/d"));
        let names: Vec<_> = registry.list().into_iter().map(|d| d.name).collect();
        assert_eq!(
            names,
            [
                "Local exports",
                "Analytics archive",
                "MinIO",
                "Team share",
                "Build archive"
            ]
        );
        assert!(registry.problems().is_empty(), "{:?}", registry.problems());
    }

    fn factories_all() -> Vec<Box<dyn FileStorageFactory>> {
        vec![
            Box::new(export_local::FolderFactory::local()),
            Box::new(export_local::FolderFactory::smb()),
            Box::new(export_local::FolderFactory::nfs()),
            Box::new(export_s3::S3Factory),
        ]
    }

    // ---- declared connections ----------------------------------------------------------------

    #[test]
    fn a_declared_connection_reads_every_setting_and_keeps_its_id() {
        let text = r#"
[[connection]]
name = "Reporting"
driver = "Postgres"
host = "db.internal"
port = 5433
user = { env = "DB_USER" }
password = { env = "DB_PASSWORD" }
database = "reports"
read_only = true
options = { sslmode = "verify-full", sslrootcert = "/etc/ca.pem" }
"#;
        let vars = &[("DB_USER", "report"), ("DB_PASSWORD", "s3cr3t")];
        let c = parse_with(text, vars);
        assert!(
            c.connection_problems.is_empty(),
            "{:?}",
            c.connection_problems
        );
        let DeclaredConnection { profile, password } = &c.connections[0];
        assert_eq!(profile.driver_kind.as_str(), "postgres");
        assert_eq!(
            (profile.host.as_str(), profile.port),
            ("db.internal", Some(5433))
        );
        assert_eq!(profile.username, "report");
        assert_eq!(profile.database.as_deref(), Some("reports"));
        assert!(profile.read_only());
        assert_eq!(profile.options["sslrootcert"], "/etc/ca.pem");
        assert_eq!(password.as_ref().unwrap().expose_secret(), "s3cr3t");
        assert!(!format!("{c:?}").contains("s3cr3t"));
        // The same after a restart; another name, another id; or one given.
        assert_eq!(parse_with(text, vars).connections[0].profile.id, profile.id);
        let other = parse_with(&text.replace("Reporting", "Other"), vars);
        assert_ne!(other.connections[0].profile.id, profile.id);
        let given = text.replace(
            "[[connection]]",
            "[[connection]]\nid = \"11111111-2222-4333-8444-555555555555\"",
        );
        assert_eq!(
            parse_with(&given, vars).connections[0]
                .profile
                .id
                .0
                .to_string(),
            "11111111-2222-4333-8444-555555555555"
        );
    }

    #[test]
    fn mistakes_in_a_connection_are_explained_and_leave_it_out() {
        let good = "[[connection]]\nname = \"ok\"\ndriver = \"postgres\"\nhost = \"h\"\n";
        for (bad, why) in [
            ("driver = \"postgres\"\nhost = \"h\"", "no `name`"),
            ("name = \"x\"\nhost = \"h\"", "`driver` is missing"),
            ("name = \"x\"\ndriver = \"mysql\"", "`host` is missing"),
            // A typo must not leave the connection writable.
            (
                "name = \"x\"\ndriver = \"mysql\"\nhost = \"h\"\nreadonly = true",
                "`readonly`",
            ),
            (
                "name = \"x\"\ndriver = \"mysql\"\nhost = \"h\"\nread_only = \"yes\"",
                "true or false",
            ),
            (
                "name = \"x\"\ndriver = \"mysql\"\nhost = \"h\"\nport = 70000",
                "`port`",
            ),
            (
                "name = \"x\"\ndriver = \"mysql\"\nhost = \"h\"\npassword = { env = \"NOPE\" }",
                "NOPE",
            ),
            (
                "name = \"x\"\ndriver = \"mysql\"\nhost = \"h\"\nid = \"7\"",
                "UUID",
            ),
            (
                "name = \"x\"\ndriver = \"mysql\"\nhost = \"h\"\noptions = { read_only = true }",
                "options",
            ),
            (
                "name = \"ok\"\ndriver = \"mysql\"\nhost = \"h\"",
                "two connections",
            ),
        ] {
            let c = parse_with(&format!("{good}[[connection]]\n{bad}\n"), &[]);
            assert_eq!(c.connections.len(), 1, "{bad}");
            assert_eq!(c.connection_problems.len(), 1, "{bad}");
            assert!(
                c.connection_problems[0].contains(why),
                "{why}: {:?}",
                c.connection_problems
            );
        }
        let table = parse_with("[connection]\nname = \"x\"", &[]);
        assert!(table.connection_problems[0].contains("[[connection]]"));
    }

    #[test]
    fn a_syntax_error_does_not_quote_the_line_that_may_hold_a_password() {
        let text = "[[connection]]\npassword = \"hunter2\" x\n";
        let message = parse(text, &env(&[]), &no_files, None).unwrap_err();
        assert!(message.contains("line 2"), "{message}");
        assert!(!message.contains("hunter2"), "{message}");
    }

    #[test]
    fn a_hosted_server_registers_no_local_folder() {
        let text = "[[export.destination]]\nname = \"Mine\"\nkind = \"local\"\npath = \"/tmp/x\"\n";
        let registry = build_registry_under(
            Policy::Hosted,
            &parse_with(text, &[]),
            &factories(),
            Path::new("/d"),
        );
        assert!(registry.list().is_empty(), "not even the default folder");
        assert!(registry.problems()[0].contains("Mine"));
    }

    #[test]
    fn the_commented_example_connections_are_valid_when_uncommented() {
        let example = include_str!("../../../fathom.example.toml");
        let mut lines = Vec::new();
        let mut in_block = false;
        for line in example.lines() {
            if line.starts_with("# [[connection]]") {
                in_block = true;
            }
            match line.strip_prefix("# ").filter(|_| in_block) {
                Some(rest) => lines.push(rest.to_owned()),
                None => {
                    in_block = false;
                    lines.push(line.to_owned());
                }
            }
        }
        let config = parse(
            &lines.join("\n"),
            &env(&[("REPORTING_DB_PASSWORD", "x")]),
            &|_| Some("from a file".into()),
            None,
        )
        .expect("valid");
        assert!(
            config.connection_problems.is_empty(),
            "{:?}",
            config.connection_problems
        );
        assert_eq!(config.connections.len(), 2);
    }
}
