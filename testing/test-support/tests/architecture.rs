//! Architecture guard: enforces the layer rules from PLAN.md section 2.
//!
//! Reads `cargo metadata` (declared dependencies, no resolution needed) and fails when a
//! workspace crate depends on something its layer must not know about.

use std::collections::BTreeSet;
use std::error::Error;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Normal,
    Build,
    Dev,
}

#[derive(Debug, Clone)]
struct Dep {
    name: String,
    kind: Kind,
}

#[derive(Debug, Clone)]
struct Package {
    name: String,
    /// Top-level directory of the crate (`core`, `integrations`, ...); `None` in synthetic graphs.
    group: Option<String>,
    deps: Vec<Dep>,
}

#[derive(Debug, PartialEq, Eq)]
enum Role {
    Domain,
    /// Pure, offline libraries that sit beside `application` and depend on `domain` only.
    Toolkit,
    /// Traits implemented by integrations and consumed by `application`.
    Ports,
    Application,
    Adapter,
    /// Everything a front end needs except drawing (`client-core`): no UI framework, no runtime.
    Client,
    Ui,
    /// Runs commands for a front end through the `Gateway` seam (in this process or remote).
    Backend,
    /// Hosts a backend for remote front ends (`server-http`).
    Server,
    App,
    TestSupport,
}

fn role_of(name: &str) -> Option<Role> {
    match name {
        "domain" => Some(Role::Domain),
        "sql-tools" => Some(Role::Toolkit),
        "ports" => Some(Role::Ports),
        "application" => Some(Role::Application),
        "client-core" => Some(Role::Client),
        n if n.starts_with("ui-") => Some(Role::Ui),
        n if n.starts_with("backend-") || n == "protocol" => Some(Role::Backend),
        n if n.starts_with("server-") => Some(Role::Server),
        "app" | "desktop" | "wiring" | "server" | "sql-wasm" => Some(Role::App),
        "test-support" => Some(Role::TestSupport),
        n if n.starts_with("db-")
            || n.starts_with("storage-")
            || n.starts_with("secrets-")
            || n.starts_with("llm-")
            || n.starts_with("export-")
            || n.starts_with("tool-") =>
        {
            Some(Role::Adapter)
        }
        _ => None,
    }
}

/// External crates that domain may use (normal and build dependencies).
const DOMAIN_ALLOWED: &[&str] = &["serde", "thiserror", "uuid"];

const DB_AND_HTTP: &[&str] = &["sqlx", "reqwest", "rusqlite", "keyring"];
const UI: &[&str] = &["egui", "eframe", "egui_extras", "gpui", "gpui-kit"];
const RUNTIME: &[&str] = &["tokio", "async-std"];

/// The top-level directory each role lives in.
fn expected_group(role: &Role) -> &'static str {
    match role {
        Role::Domain | Role::Toolkit | Role::Ports | Role::Application => "core",
        Role::Adapter => "integrations",
        Role::Client | Role::Ui => "ui",
        Role::Backend | Role::Server => "backends",
        Role::App => "apps",
        Role::TestSupport => "testing",
    }
}

/// Workspace crates a crate of the given role may depend on.
fn allowed_workspace_deps(role: &Role) -> Option<&'static [&'static str]> {
    match role {
        Role::Domain => Some(&[]),
        Role::Toolkit => Some(&["domain"]),
        Role::Ports => Some(&["domain", "sql-tools"]),
        Role::Application => Some(&["domain", "ports", "sql-tools"]),
        // Integrations implement `ports`; they never see the use cases.
        Role::Adapter | Role::TestSupport => Some(&["domain", "ports", "sql-tools"]),
        Role::Client => Some(&["domain", "application", "sql-tools"]),
        Role::Ui => Some(&["domain", "application", "client-core", "sql-tools"]),
        // `sql-tools` is the pure toolkit beside `domain`.
        Role::Backend => Some(&[
            "domain",
            "application",
            "client-core",
            "protocol",
            "sql-tools",
        ]),
        Role::Server => Some(&[
            "domain",
            "application",
            "client-core",
            "protocol",
            "backend-local",
        ]),
        Role::App => None, // anything
    }
}

/// External crates a role must never depend on, whatever the dependency kind.
fn forbidden_external(role: &Role) -> Vec<&'static str> {
    let join = |parts: &[&[&'static str]]| parts.iter().flat_map(|p| p.iter().copied()).collect();
    match role {
        Role::Domain | Role::Toolkit => join(&[DB_AND_HTTP, UI, RUNTIME]),
        Role::Ports | Role::Application => join(&[DB_AND_HTTP, UI]),
        Role::Client => join(&[DB_AND_HTTP, UI, RUNTIME]),
        Role::Ui => join(&[DB_AND_HTTP]),
        Role::Backend | Role::Server => join(&[DB_AND_HTTP, UI]),
        Role::Adapter => join(&[UI]),
        Role::TestSupport | Role::App => vec![],
    }
}

fn check(packages: &[Package]) -> Vec<String> {
    let workspace: BTreeSet<&str> = packages.iter().map(|p| p.name.as_str()).collect();
    let mut violations = Vec::new();

    for pkg in packages {
        let Some(role) = role_of(&pkg.name) else {
            violations.push(format!(
                "`{}` is not covered by the architecture rules; classify it in role_of()",
                pkg.name
            ));
            continue;
        };
        let forbidden = forbidden_external(&role);
        if let Some(group) = &pkg.group
            && group != expected_group(&role)
        {
            violations.push(format!(
                "`{}` is in `{group}/` but its role belongs in `{}/`",
                pkg.name,
                expected_group(&role)
            ));
        }

        for dep in &pkg.deps {
            if workspace.contains(dep.name.as_str()) {
                // Any crate may use the shared test helpers as a dev-dependency.
                if dep.kind == Kind::Dev && dep.name == "test-support" {
                    continue;
                }
                // An integration's tests may drive it through a use case.
                if dep.kind == Kind::Dev && role == Role::Adapter && dep.name == "application" {
                    continue;
                }
                if let Some(allowed) = allowed_workspace_deps(&role)
                    && !allowed.contains(&dep.name.as_str())
                {
                    violations.push(format!(
                        "`{}` must not depend on workspace crate `{}`",
                        pkg.name, dep.name
                    ));
                }
                continue;
            }

            if forbidden.contains(&dep.name.as_str()) {
                violations.push(format!(
                    "`{}` must not depend on `{}` (forbidden for its layer)",
                    pkg.name, dep.name
                ));
            } else if role == Role::Domain
                && dep.kind != Kind::Dev
                && !DOMAIN_ALLOWED.contains(&dep.name.as_str())
            {
                violations.push(format!(
                    "`domain` may only depend on {DOMAIN_ALLOWED:?}, found `{}`",
                    dep.name
                ));
            }
        }
    }
    violations
}

fn load_workspace() -> Result<Vec<Package>, Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--manifest-path",
        ])
        .arg(root)
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    let meta: Value = serde_json::from_slice(&out.stdout)?;
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()?;
    let mut packages = Vec::new();
    for p in meta["packages"]
        .as_array()
        .ok_or("no packages in metadata")?
    {
        let name = p["name"].as_str().ok_or("package without name")?.to_owned();
        let mut deps = Vec::new();
        for d in p["dependencies"]
            .as_array()
            .ok_or("package without dependencies")?
        {
            let kind = match d["kind"].as_str() {
                None => Kind::Normal,
                Some("build") => Kind::Build,
                Some("dev") => Kind::Dev,
                Some(other) => return Err(format!("unknown dependency kind `{other}`").into()),
            };
            deps.push(Dep {
                name: d["name"]
                    .as_str()
                    .ok_or("dependency without name")?
                    .to_owned(),
                kind,
            });
        }
        let manifest = p["manifest_path"]
            .as_str()
            .ok_or("package without manifest")?;
        let group = Path::new(manifest)
            .strip_prefix(&workspace_root)
            .ok()
            .and_then(|rel| rel.components().next())
            .map(|c| c.as_os_str().to_string_lossy().into_owned());
        packages.push(Package { name, group, deps });
    }
    Ok(packages)
}

#[test]
fn workspace_respects_layer_rules() -> Result<(), Box<dyn Error>> {
    let packages = load_workspace()?;
    assert!(
        packages.iter().all(|p| p.group.is_some()),
        "every crate must resolve to a top-level directory"
    );
    assert!(
        packages.iter().any(|p| p.name == "domain"),
        "workspace not loaded"
    );
    let violations = check(&packages);
    assert!(
        violations.is_empty(),
        "architecture violations:\n  {}",
        violations.join("\n  ")
    );
    Ok(())
}

// --- the rules themselves are tested against synthetic graphs ---

fn pkg(name: &str, deps: &[(&str, Kind)]) -> Package {
    Package {
        name: name.into(),
        group: None,
        deps: deps
            .iter()
            .map(|(n, k)| Dep {
                name: (*n).into(),
                kind: *k,
            })
            .collect(),
    }
}

fn valid_graph() -> Vec<Package> {
    use Kind::{Dev, Normal};
    vec![
        pkg(
            "domain",
            &[("serde", Normal), ("thiserror", Normal), ("uuid", Normal)],
        ),
        pkg("ports", &[("domain", Normal), ("async-trait", Normal)]),
        pkg(
            "application",
            &[
                ("domain", Normal),
                ("ports", Normal),
                ("async-trait", Normal),
                ("sqlparser", Normal),
            ],
        ),
        pkg(
            "db-postgres",
            &[("ports", Normal), ("domain", Normal), ("sqlx", Normal)],
        ),
        pkg(
            "db-mysql",
            &[("ports", Normal), ("sqlx", Normal), ("test-support", Dev)],
        ),
        pkg("export-local", &[("ports", Normal), ("tokio", Normal)]),
        pkg("llm-ollama", &[("ports", Normal), ("reqwest", Normal)]),
        pkg(
            "storage-sqlite",
            &[("ports", Normal), ("rusqlite", Normal), ("keyring", Normal)],
        ),
        pkg(
            "client-core",
            &[("application", Normal), ("domain", Normal)],
        ),
        pkg(
            "ui-egui",
            &[
                ("application", Normal),
                ("client-core", Normal),
                ("domain", Normal),
                ("eframe", Normal),
            ],
        ),
        pkg(
            "backend-local",
            &[
                ("application", Normal),
                ("client-core", Normal),
                ("tokio", Normal),
            ],
        ),
        pkg("test-support", &[("ports", Normal), ("domain", Normal)]),
        pkg(
            "app",
            &[
                ("db-postgres", Normal),
                ("db-mysql", Normal),
                ("ui-egui", Normal),
                ("backend-local", Normal),
            ],
        ),
    ]
}

fn with_extra_dep(crate_name: &str, dep: &str, kind: Kind) -> Vec<Package> {
    let mut graph = valid_graph();
    if let Some(p) = graph.iter_mut().find(|p| p.name == crate_name) {
        p.deps.push(Dep {
            name: dep.into(),
            kind,
        });
    }
    graph
}

#[test]
fn valid_graph_passes() {
    assert_eq!(check(&valid_graph()), Vec::<String>::new());
}

#[test]
fn sqlx_in_domain_is_rejected() {
    let v = check(&with_extra_dep("domain", "sqlx", Kind::Normal));
    assert_eq!(v.len(), 1, "{v:?}");
    assert!(v[0].contains("`domain` must not depend on `sqlx`"));
}

#[test]
fn tokio_in_domain_is_rejected_even_as_dev_dependency() {
    assert_eq!(
        check(&with_extra_dep("domain", "tokio", Kind::Dev)).len(),
        1
    );
}

#[test]
fn unlisted_crate_in_domain_is_rejected() {
    assert_eq!(
        check(&with_extra_dep("domain", "chrono", Kind::Normal)).len(),
        1
    );
}

#[test]
fn drivers_and_ui_in_application_are_rejected() {
    for bad in ["sqlx", "reqwest", "egui", "rusqlite"] {
        assert_eq!(
            check(&with_extra_dep("application", bad, Kind::Normal)).len(),
            1,
            "{bad}"
        );
    }
}

#[test]
fn adapters_must_not_depend_on_each_other() {
    let v = check(&with_extra_dep("db-mysql", "db-postgres", Kind::Normal));
    assert_eq!(v.len(), 1, "{v:?}");
}

#[test]
fn export_adapters_follow_the_adapter_rules() {
    assert_eq!(
        check(&with_extra_dep("export-local", "db-postgres", Kind::Normal)).len(),
        1,
        "adapters must not depend on each other"
    );
    assert_eq!(
        check(&with_extra_dep("export-local", "egui", Kind::Normal)).len(),
        1
    );
    assert_eq!(
        check(&with_extra_dep("ui-egui", "export-local", Kind::Normal)).len(),
        1,
        "the UI never imports an adapter"
    );
}

#[test]
fn ui_must_not_import_adapters_or_drivers() {
    assert_eq!(
        check(&with_extra_dep("ui-egui", "db-postgres", Kind::Normal)).len(),
        1
    );
    assert_eq!(
        check(&with_extra_dep("ui-egui", "sqlx", Kind::Normal)).len(),
        1
    );
}

#[test]
fn the_gpui_front_end_follows_the_same_rules_as_the_egui_one() {
    let with = |dep: &str, kind| {
        let mut graph = valid_graph();
        graph.push(pkg(
            "ui-gpui",
            &[("client-core", Kind::Normal), ("gpui-kit", Kind::Normal)],
        ));
        if let Some(p) = graph.iter_mut().find(|p| p.name == "ui-gpui") {
            p.deps.push(Dep {
                name: dep.into(),
                kind,
            });
        }
        check(&graph).len()
    };
    assert_eq!(with("sql-tools", Kind::Normal), 0);
    for bad in ["db-postgres", "export-local", "sqlx"] {
        assert_eq!(with(bad, Kind::Normal), 1, "{bad}");
    }
    let mut graph = valid_graph();
    graph.push(pkg("backend-local-2", &[("ui-gpui", Kind::Normal)]));
    graph.push(pkg("ui-gpui", &[]));
    assert_eq!(check(&graph).len(), 1, "a backend never draws");
    assert_eq!(
        check(&with_extra_dep("client-core", "gpui-kit", Kind::Normal)).len(),
        1
    );
    let mut graph = valid_graph();
    graph.push(pkg("desktop", &[("db-sqlite", Kind::Normal)]));
    assert_eq!(check(&graph).len(), 0, "the shell may wire anything");
}

#[test]
fn inner_layers_must_not_depend_outward() {
    assert_eq!(
        check(&with_extra_dep("application", "ui-egui", Kind::Normal)).len(),
        1
    );
    assert_eq!(
        check(&with_extra_dep("domain", "application", Kind::Normal)).len(),
        1
    );
    assert_eq!(
        check(&with_extra_dep("db-mysql", "app", Kind::Normal)).len(),
        1
    );
}

#[test]
fn integrations_depend_on_ports_not_on_use_cases() {
    let v = check(&with_extra_dep("db-mysql", "application", Kind::Normal));
    assert_eq!(v.len(), 1, "{v:?}");
    assert_eq!(
        check(&with_extra_dep("db-mysql", "application", Kind::Dev)).len(),
        0,
        "tests may drive an integration through a use case"
    );
    assert_eq!(
        check(&with_extra_dep("ports", "application", Kind::Normal)).len(),
        1
    );
}

#[test]
fn a_crate_in_the_wrong_directory_is_rejected() {
    let mut graph = valid_graph();
    if let Some(p) = graph.iter_mut().find(|p| p.name == "db-mysql") {
        p.group = Some("core".into());
    }
    assert_eq!(check(&graph).len(), 1);
}

#[test]
fn client_core_has_no_ui_framework_and_no_runtime() {
    for bad in ["egui", "eframe", "tokio", "reqwest"] {
        assert_eq!(
            check(&with_extra_dep("client-core", bad, Kind::Normal)).len(),
            1,
            "{bad}"
        );
    }
}

#[test]
fn front_ends_reach_a_backend_only_through_client_core() {
    assert_eq!(
        check(&with_extra_dep("ui-egui", "backend-local", Kind::Normal)).len(),
        1
    );
    assert_eq!(
        check(&with_extra_dep("backend-local", "ui-egui", Kind::Normal)).len(),
        1
    );
    assert_eq!(
        check(&with_extra_dep("backend-local", "eframe", Kind::Normal)).len(),
        1
    );
}

#[test]
fn unclassified_crate_is_rejected() {
    let mut graph = valid_graph();
    graph.push(pkg("mystery", &[]));
    assert_eq!(check(&graph).len(), 1);
}
