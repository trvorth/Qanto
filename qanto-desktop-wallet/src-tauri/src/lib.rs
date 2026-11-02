#![allow(clippy::incompatible_msrv)]

mod app;
mod discovery;
mod fleet;
mod hardware;
mod keystore;
mod mining;
mod nodectl;
mod oauth;
mod settings;
mod tx;
mod updater;
mod watchdog;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    app::run();
}
