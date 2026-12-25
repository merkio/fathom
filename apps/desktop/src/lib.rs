//! What the shell gives the front end: the client over an in-process backend, and the window's
//! place, kept in the data directory.

use std::rc::Rc;

use application::usecases::UseCases;
use client_core::{Keymap, Notify};
use futures::executor::block_on;
use ui_gpui::Setup;
use wiring::Wired;

/// The client a window draws: the use cases in this process behind `client-core`'s gateway.
pub fn connect(
    use_cases: std::sync::Arc<UseCases>,
    keymap: Keymap,
    notify: Notify,
) -> client_core::Client {
    let mut presenter =
        client_core::Presenter::new(use_cases.dialects(), use_cases.llm_providers());
    presenter.set_keymap(keymap);
    presenter.set_host(use_cases.host_info());
    let gateway = backend_local::LocalGateway::spawn(use_cases, notify);
    client_core::Client::new(presenter, Box::new(gateway))
}

pub fn setup(wired: Wired) -> anyhow::Result<Setup> {
    let keymap = Keymap::with_overrides(&wired.config.keys);
    for problem in keymap.problems() {
        tracing::warn!(problem = %problem, "keyboard shortcut configuration");
    }
    let use_cases = wired.use_cases;
    // Read before the window opens; the store answers at once.
    let layout = block_on(use_cases.window_layout.load())?;
    let store = use_cases.clone();
    Ok(Setup {
        connect: Box::new(move |notify| connect(use_cases, keymap, notify)),
        layout,
        save_layout: Rc::new(move |layout| {
            if let Err(e) = block_on(store.window_layout.save(layout)) {
                tracing::warn!(error = %e, "could not save the window layout");
            }
        }),
    })
}
