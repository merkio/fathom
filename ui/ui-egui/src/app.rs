//! eframe application: glue between the client (presenter + gateway) and the views.

use application::usecases::ThemePreference;
use client_core::{Client, Notify};
use eframe::egui;

use crate::theme;
use crate::views;

pub struct FathomApp {
    client: Client,
    /// The theme last installed into egui (re-applied only when the preference changes).
    applied_theme: ThemePreference,
}

impl FathomApp {
    /// `connect` builds the client; it receives the function that wakes the UI up, which the
    /// backend calls after queuing an event.
    pub fn new(ctx: &egui::Context, connect: impl FnOnce(Notify) -> Client) -> Self {
        let repaint = ctx.clone();
        Self::from_client(
            ctx,
            connect(std::sync::Arc::new(move || repaint.request_repaint())),
        )
    }

    /// For front ends that build the client themselves, for example after an asynchronous
    /// handshake with a remote backend.
    pub fn from_client(ctx: &egui::Context, client: Client) -> Self {
        theme::apply(ctx, ThemePreference::System);
        Self {
            client,
            applied_theme: ThemePreference::System,
        }
    }
}

impl eframe::App for FathomApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.client.receive();
        let presenter = &mut self.client.presenter;
        if presenter.prefs.theme != self.applied_theme {
            self.applied_theme = presenter.prefs.theme;
            theme::apply(ui.ctx(), self.applied_theme);
        }
        views::show(ui, presenter);
        self.client.flush();
    }
}

/// Opens the main window and blocks until it is closed. (Native only; the web front end hosts
/// `FathomApp` itself.)
#[cfg(not(target_arch = "wasm32"))]
pub fn run(connect: impl FnOnce(Notify) -> Client + 'static) -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Fathom")
            .with_inner_size([1280.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Fathom",
        options,
        Box::new(move |cc| Ok(Box::new(FathomApp::new(&cc.egui_ctx, connect)))),
    )
}
