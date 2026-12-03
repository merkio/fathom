//! egui front end: the views, the theme and the eframe glue. Screen state and behaviour live in
//! `client-core`; this crate only draws and feeds it input.

pub mod app;
mod keys;
pub mod theme;
mod views;

pub use app::FathomApp;
#[cfg(not(target_arch = "wasm32"))]
pub use app::run;
