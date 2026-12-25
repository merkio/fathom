//! The desktop shell: wires the application (see the `wiring` crate) and opens the egui window.

// A GUI program: no console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use anyhow::anyhow;

fn main() -> anyhow::Result<()> {
    let wired = wiring::build(application::policy::Policy::Desktop)?;
    let keymap = client_core::Keymap::with_overrides(&wired.config.keys);
    for problem in keymap.problems() {
        tracing::warn!(problem = %problem, "keyboard shortcut configuration");
    }
    // The front end (egui) and the backend (use cases in this process) meet in `client-core`.
    let use_cases = wired.use_cases;
    ui_egui::run(move |notify| {
        let mut presenter =
            client_core::Presenter::new(use_cases.dialects(), use_cases.llm_providers());
        presenter.set_keymap(keymap);
        presenter.set_host(use_cases.host_info());
        let gateway = backend_local::LocalGateway::spawn(use_cases, notify);
        client_core::Client::new(presenter, Box::new(gateway))
    })
    .map_err(|e| anyhow!("{e}"))
}
