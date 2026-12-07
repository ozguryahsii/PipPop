//! Desktop entry point; everything lives in the library (`lib.rs`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    pippop_app::run()
}
