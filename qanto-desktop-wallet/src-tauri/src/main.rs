// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(clippy::incompatible_msrv)]


fn main() {
    qanto_desktop_wallet_lib::run()
}
