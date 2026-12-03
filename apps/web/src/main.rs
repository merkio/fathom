//! The browser shell: the egui front end running as WebAssembly, talking to `fathom-server` over
//! a WebSocket. Build with `trunk build --release` in this directory, then serve `dist/` with
//! `FATHOM_WEB_DIR=apps/web/dist fathom-server` and open the URL it prints (it ends in
//! `#token=...`, which this page reads and sends in the handshake).

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("fathom-web is the browser front end: build it with `trunk build` (wasm32).");
}

#[cfg(target_arch = "wasm32")]
mod browser;

#[cfg(target_arch = "wasm32")]
fn main() {
    browser::start();
}
