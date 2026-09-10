#![allow(clippy::incompatible_msrv)]

mod app;
mod keystore;
mod tx;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    app::run();
}
