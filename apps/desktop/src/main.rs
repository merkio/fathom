//! The GPUI desktop shell: wires the application (see the `wiring` crate) and opens the window.

// A GUI program: no console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    let wired = wiring::build(application::policy::Policy::Desktop)?;
    ui_gpui::run(desktop::setup(wired)?).map_err(anyhow::Error::msg)
}
