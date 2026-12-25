//! The GPUI desktop shell: wires the application (see the `wiring` crate) and opens the window.

// A GUI program: no console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

// The driver gives any process of the same user full control of the window: it must never be
// in a build that is handed out. `testing/test-support/tests/release.rs` checks the rest.
#[cfg(all(feature = "ui-driver", not(debug_assertions)))]
compile_error!("the `ui-driver` feature is for test builds only, never a release build");

fn main() -> anyhow::Result<()> {
    let wired = wiring::build(application::policy::Policy::Desktop)?;
    ui_gpui::run(desktop::setup(wired)?).map_err(anyhow::Error::msg)
}
