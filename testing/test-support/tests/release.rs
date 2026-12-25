//! What must hold of anything built to be handed out. gpui-kit's in-process driver gives any
//! process of the same user full control of the window: only the `ui-driver` feature of the
//! GPUI shell may switch it on, nothing turns that feature on by itself, and no manifest ever
//! enables `driver-in-release`. `apps/desktop/src/main.rs` refuses to compile the feature
//! without debug assertions, and the release workflow looks for the driver in what it built.

use std::error::Error;
use std::path::{Path, PathBuf};

fn manifests(dir: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if path.is_dir() && !matches!(name, "target" | "node_modules" | ".git") {
            manifests(&path, found)?;
        } else if name == "Cargo.toml" {
            found.push(path);
        }
    }
    Ok(())
}

#[test]
fn the_ui_driver_is_only_in_the_test_feature() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    manifests(&root, &mut found)?;
    assert!(found.len() > 20, "the workspace's manifests");
    let mut enabling = Vec::new();
    for path in found {
        let text = std::fs::read_to_string(&path)?;
        for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
            assert!(
                !line.contains("driver-in-release"),
                "{}: {line}",
                path.display()
            );
            if line.contains("gpui-kit/driver")
                || (line.contains("gpui-kit") && line.contains("\"driver\""))
            {
                enabling.push((path.clone(), line.trim().to_owned()));
            }
            // A dependency on the shell, or a default, that switches the feature on.
            assert!(
                !(line.contains("ui-driver") && line.trim_start().starts_with("default")),
                "{}: {line}",
                path.display()
            );
            assert!(
                !(line.contains("desktop") && line.contains("ui-driver")),
                "{}: {line}",
                path.display()
            );
        }
    }
    assert_eq!(enabling.len(), 1, "{enabling:?}");
    assert!(enabling[0].0.ends_with("apps/desktop/Cargo.toml"));
    assert_eq!(enabling[0].1, r#"ui-driver = ["gpui-kit/driver"]"#);
    let main = std::fs::read_to_string(root.join("apps/desktop/src/main.rs"))?;
    assert!(main.contains(r#"all(feature = "ui-driver", not(debug_assertions))"#));
    Ok(())
}
