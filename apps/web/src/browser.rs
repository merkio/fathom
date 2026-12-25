//! Browser start-up and the connect-then-draw state machine.

use backend_remote::{Progress, RemoteConnection};
use client_core::{Client, Keymap, Presenter};
use eframe::egui;
use secrecy::SecretString;
use ui_egui::FathomApp;
use wasm_bindgen_futures::wasm_bindgen::JsCast;

const CANVAS_ID: &str = "fathom_canvas";

pub fn start() {
    wasm_bindgen_futures::spawn_local(async {
        let result = async {
            let document = web_sys::window()
                .and_then(|w| w.document())
                .ok_or("no document")?;
            let canvas = document
                .get_element_by_id(CANVAS_ID)
                .ok_or("no canvas element")?
                .dyn_into::<web_sys::HtmlCanvasElement>()
                .map_err(|_| "the element is not a canvas")?;
            eframe::WebRunner::new()
                .start(
                    canvas,
                    eframe::WebOptions::default(),
                    Box::new(|cc| Ok(Box::new(WebApp::new(&cc.egui_ctx)))),
                )
                .await
                .map_err(|e| format!("{e:?}"))
        }
        .await;
        if let Err(message) = result {
            web_sys::console::error_1(&format!("Fathom failed to start: {message}").into());
        }
    });
}

/// `ws(s)://<this host>/ws` and the token from `#token=...`.
fn server_address() -> Result<(String, SecretString), String> {
    let location = web_sys::window().ok_or("no window")?.location();
    let host = location.host().map_err(|_| "no host")?;
    let scheme = if location.protocol().is_ok_and(|p| p == "https:") {
        "wss"
    } else {
        "ws"
    };
    let hash = location.hash().unwrap_or_default();
    let token = hash
        .trim_start_matches('#')
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
        .filter(|t| !t.is_empty())
        .ok_or("Open the address that fathom-server printed: it ends in #token=...")?;
    Ok((
        format!("{scheme}://{host}/ws"),
        SecretString::from(token.to_owned()),
    ))
}

/// Plain text that stays readable before the app's theme is applied.
fn notice(text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .size(18.0)
        .color(egui::Color32::LIGHT_GRAY)
}

enum Stage {
    Connecting(RemoteConnection),
    Ready(Box<FathomApp>),
    Failed(String),
}

struct WebApp {
    stage: Stage,
}

impl WebApp {
    fn new(ctx: &egui::Context) -> Self {
        let wake = ctx.clone();
        let stage = match server_address().and_then(|(url, token)| {
            RemoteConnection::connect(
                &url,
                token,
                std::sync::Arc::new(move || wake.request_repaint()),
            )
        }) {
            Ok(connection) => Stage::Connecting(connection),
            Err(message) => Stage::Failed(message),
        };
        Self { stage }
    }
}

impl eframe::App for WebApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Stage::Connecting(connection) = &mut self.stage {
            match connection.poll() {
                Progress::Waiting => {}
                Progress::Failed(message) => self.stage = Stage::Failed(message),
                Progress::Ready(welcome) => {
                    let Stage::Connecting(connection) =
                        std::mem::replace(&mut self.stage, Stage::Failed(String::new()))
                    else {
                        return;
                    };
                    let dialects = welcome
                        .dialects
                        .into_iter()
                        .map(protocol::DialectInfo::into_dialect)
                        .collect();
                    let mut presenter = Presenter::new(dialects, welcome.llm_providers);
                    presenter.set_keymap(Keymap::default());
                    presenter.set_host(welcome.host);
                    let client = Client::new(presenter, Box::new(connection.into_gateway()));
                    self.stage = Stage::Ready(Box::new(FathomApp::from_client(ui.ctx(), client)));
                }
            }
        }
        match &mut self.stage {
            Stage::Ready(app) => app.ui(ui, frame),
            Stage::Connecting(_) => {
                ui.centered_and_justified(|ui| {
                    ui.label(notice("Connecting to the Fathom server..."))
                });
            }
            Stage::Failed(message) => {
                ui.centered_and_justified(|ui| ui.label(notice(message)));
            }
        }
    }
}
